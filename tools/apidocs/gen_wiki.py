"""Generate the wiki: reflection dump (api.json) + descriptions (desc/*.md) + guides (guides/*.md) -> wiki dir.

usage: python -I gen_wiki.py <out_dir>
"""
import json, os, re, sys, glob, shutil
from collections import defaultdict, OrderedDict

S = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, S)
import descparse

OUT = sys.argv[1]
LINK_PREFIX = os.environ.get('ZENGINE_WIKI_PREFIX', 'https://gitflic.ru/project/batir2006/zengine/wiki/page?file=')
LINK_EXT = os.environ.get('ZENGINE_WIKI_EXT', '.md')   # '' -> [x](Page) ; '.md' -> [x](Page.md)
REPO_NAME = 'ZEngine'

api = json.load(open(os.path.join(S, 'api.json'), encoding='utf-8'))

# ---------------------------------------------------------------- descriptions
descs = {}
for p in sorted(glob.glob(os.path.join(S, 'desc', '*.md'))):
    for k, v in descparse.parse(p).items():
        descs[k] = v


def is_todo(s):
    return (not s) or s.strip().upper() == 'TODO'


# ---------------------------------------------------------------- naming
NS_PREFIX = OrderedDict([
    ('ZEngine', ''),
    ('ZEngine.UIElements', 'UIElements-'),
    ('ZEngine.UI', 'UI-'),
    ('ZEngine.AI', 'AI-'),
    ('ZEngine.Animations', 'Animations-'),
    ('ZEngine.Audio', 'Audio-'),
    ('ZEngine.Playables', 'Playables-'),
    ('ZEngine.Timeline', 'Timeline-'),
    ('ZEngine.Build', 'Build-'),
    ('ZEngine.Testing', 'Testing-'),
    ('ZEngine.Networking', 'Networking-'),
    ('ZEngine.InputSystem', 'InputSystem-'),
    ('ZEngine.Tilemaps', 'Tilemaps-'),
    ('ZEngine.Scripting.LifecycleManagement', 'CodeLifecycle-'),
    ('ZEngine.Jobs', 'Jobs-'),
    ('ZEngine.Jobs.LowLevel.Unsafe', 'Jobs-'),
    ('ZEngine.Collections', 'Collections-'),
    ('ZEngine.Collections.LowLevel.Unsafe', 'Collections-'),
    ('ZEngine.Burst', 'Burst-'),
    ('ZEngine.Burst.CompilerServices', 'Burst-'),
    ('ZEngine.Rendering', 'Rendering-'),
    ('ZEngine.Rendering.Universal', 'Rendering-'),
    ('ZEngine.VFX', 'VFX-'),
    ('ZEngine.Entities', 'Entities-'),
    ('ZEngine.Transforms', 'Transforms-'),
    ('ZEngine.Modeling', 'Modeling-'),
    ('ZEngine.Profiling', 'Profiling-'),
    ('ZEngine.Serialization', 'Serialization-'),
    ('ZEngineEditor', 'Editor-'),
    ('ZEngineEditor.AssetImporters', 'Editor-'),
    ('ZEngineEditor.EditorTools', 'Editor-'),
    ('ZEngineEditor.Overlays', 'Editor-'),
])

NS_TITLE = {
    'ZEngine': ('ZEngine', 'Основное runtime-API: объекты, компоненты, математика, физика, ввод, графика, звук.'),
    'ZEngine.UI': ('ZEngine.UI', 'Canvas-интерфейс (uGUI-подобный): Canvas, RectTransform, Text, Image, Button, Toggle, Slider.'),
    'ZEngine.UIElements': ('ZEngine.UIElements', 'UI Toolkit: VisualElement, стили, контролы, события, UXML/USS.'),
    'ZEngine.AI': ('ZEngine.AI', 'Навигация: NavMesh, NavMeshAgent, препятствия, Off-Mesh связи.'),
    'ZEngine.Animations': ('ZEngine.Animations', 'Playable-узлы анимации: клипы, микшеры, слои.'),
    'ZEngine.Audio': ('ZEngine.Audio', 'Playable-узлы звука.'),
    'ZEngine.Playables': ('ZEngine.Playables', 'PlayableGraph и поведения (ScriptPlayable).'),
    'ZEngine.Timeline': ('ZEngine.Timeline', 'Timeline: PlayableDirector, дорожки, клипы, маркеры.'),
    'ZEngine.Build': ('ZEngine.Build', 'Хуки сборки игры и отчёт сборки.'),
    'ZEngine.Testing': ('ZEngine.Testing', 'Тестовый фреймворк: Assert, атрибуты, замеры производительности.'),
    'ZEngine.Networking': ('ZEngine.Networking', 'HTTP-запросы: WebRequest, загрузчики, формы.'),
    'ZEngine.InputSystem': ('ZEngine.InputSystem', 'Input System: действия, карты, привязки, перепривязка.'),
    'ZEngine.Tilemaps': ('ZEngine.Tilemaps', 'Тайлмапы: Tilemap, рендерер и коллайдер.'),
    'ZEngine.Scripting.LifecycleManagement': ('ZEngine.Scripting.LifecycleManagement', 'Атрибуты жизненного цикла кода: загрузка, выгрузка, режимы редактора.'),
    'ZEngine.Jobs': ('ZEngine.Jobs', 'Задания: IJob, IJobParallelFor, IJobFor, JobHandle и зависимости.'),
    'ZEngine.Jobs.LowLevel.Unsafe': ('ZEngine.Jobs.LowLevel.Unsafe', 'Низкоуровневое API заданий: JobsUtility.'),
    'ZEngine.Collections': ('ZEngine.Collections', 'Нативные контейнеры для заданий и Burst: NativeArray, NativeList, NativeHashMap, FixedString.'),
    'ZEngine.Collections.LowLevel.Unsafe': ('ZEngine.Collections.LowLevel.Unsafe', 'Небезопасные контейнеры и память: UnsafeList, UnsafeUtility, AtomicSafetyHandle.'),
    'ZEngine.Burst': ('ZEngine.Burst', 'Burst: BurstCompile, BurstCompiler, FunctionPointer, SharedStatic.'),
    'ZEngine.Burst.CompilerServices': ('ZEngine.Burst.CompilerServices', 'Подсказки компилятору Burst.'),
    'ZEngine.Rendering': ('ZEngine.Rendering', 'Конвейер рендера и его настройки.'),
    'ZEngine.Rendering.Universal': ('ZEngine.Rendering.Universal', 'Компоненты универсального конвейера рендера.'),
    'ZEngine.VFX': ('ZEngine.VFX', 'Графы визуальных эффектов (VisualEffect).'),
    'ZEngine.Entities': ('ZEngine.Entities', 'ECS (Entity Component System): World, EntityManager, SystemBase, ISystem, запросы и буферы команд.'),
    'ZEngine.Transforms': ('ZEngine.Transforms', 'ECS-компоненты трансформаций: LocalTransform, LocalToWorld, Parent.'),
    'ZEngine.Modeling': ('ZEngine.Modeling', 'Программное моделирование, сессии правки сеток и рендер листов видов (ModelSession, ModelTools).'),
    'ZEngine.Profiling': ('ZEngine.Profiling', 'Профилирование CPU/GPU и памяти из скриптов: Profiler, ProfilerMarker, ProfilerRecorder, CustomSampler.'),
    'ZEngine.Serialization': ('ZEngine.Serialization', 'Атрибуты совместимости сериализации (FormerlySerializedAsAttribute).'),
    'ZEngineEditor': ('ZEngineEditor', 'API расширения редактора: окна, Inspector, SerializedObject, Handles, Undo, Selection.'),
    'ZEngineEditor.AssetImporters': ('ZEngineEditor.AssetImporters', 'Импорт ассетов: ScriptedImporter, AssetPostprocessor, настройки импортёров.'),
    'ZEngineEditor.EditorTools': ('ZEngineEditor.EditorTools', 'Инструменты сцены (EditorTool).'),
    'ZEngineEditor.Overlays': ('ZEngineEditor.Overlays', 'Оверлеи окна Scene.'),
}

SECTION_OF_NS = [
    ('Runtime', ['ZEngine', 'ZEngine.UI', 'ZEngine.UIElements', 'ZEngine.AI', 'ZEngine.Tilemaps',
                 'ZEngine.InputSystem', 'ZEngine.Networking', 'ZEngine.Playables', 'ZEngine.Animations',
                 'ZEngine.Audio', 'ZEngine.Timeline', 'ZEngine.Rendering', 'ZEngine.Rendering.Universal',
                 'ZEngine.VFX', 'ZEngine.Serialization']),
    ('ECS, задания, Burst и коллекции', ['ZEngine.Entities', 'ZEngine.Transforms', 'ZEngine.Jobs',
                                         'ZEngine.Jobs.LowLevel.Unsafe', 'ZEngine.Collections',
                                         'ZEngine.Collections.LowLevel.Unsafe', 'ZEngine.Burst',
                                         'ZEngine.Burst.CompilerServices']),
    ('Инструменты и жизненный цикл', ['ZEngine.Modeling', 'ZEngine.Profiling', 'ZEngine.Scripting.LifecycleManagement',
                                      'ZEngine.Testing', 'ZEngine.Build']),
    ('Редактор', ['ZEngineEditor', 'ZEngineEditor.AssetImporters', 'ZEngineEditor.EditorTools', 'ZEngineEditor.Overlays']),
]


def ns_slug(ns):
    if ns == 'ZEngine':
        return 'API-ZEngine'
    short = ns.replace('ZEngine.', '').replace('ZEngineEditor.', 'Editor-')
    if ns == 'ZEngineEditor':
        return 'API-Editor'
    return 'API-' + short.replace('.', '-')


def clean_name(n):
    return re.sub(r'<([^>]*)>', lambda m: '-' + m.group(1).replace(', ', '-').replace(',', '-'), n)


types = []   # flat list of top-level type dicts
for t in api:
    t['slug'] = NS_PREFIX[t['namespace']] + clean_name(t['name'])
    types.append(t)

# slug uniqueness (case-insensitive: Windows / Gollum)
seen = {}
for t in types:
    k = t['slug'].lower()
    if k in seen:
        raise SystemExit(f"slug collision: {t['fullName']} vs {seen[k]}")
    seen[k] = t['fullName']

by_full = {}          # 'ZEngine.Transform' -> type
by_name = defaultdict(list)   # 'Transform' -> [types]
for t in types:
    key = t['namespace'] + '.' + t['name']
    by_full[key] = t
    base = re.sub(r'<.*', '', t['name'])
    by_name[base].append(t)


def resolve(name, ctx_ns):
    """name: identifier w/o generics. returns type dict or None"""
    c = by_name.get(name)
    if not c:
        return None
    if len(c) == 1:
        return c[0]
    for t in c:
        if t['namespace'] == ctx_ns:
            return t
    for t in c:
        if t['namespace'] == 'ZEngine':
            return t
    return None


def link(slug, text=None):
    text = text or slug
    if '<' in text and '`' not in text:
        text = '`' + text + '`'
    return f'[{text}]({LINK_PREFIX}{slug}{LINK_EXT})'


def tlink(t, ctx_ns=None):
    return link(t['slug'], re.sub(r'<.*', '', t['name']) if False else t['name'].replace('<', '&lt;').replace('>', '&gt;') if False else t['name'])


IDENT = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')


def type_md(tstr, ctx_ns):
    """Render a C# type string: simple known types linked, everything else in a code span."""
    m = re.match(r'^([A-Za-z_]\w*)((?:\?|\[,*\])*)$', tstr)
    if m:
        ref = resolve(m.group(1), ctx_ns)
        if ref is not None:
            suffix = m.group(2)
            return link(ref['slug'], m.group(1)) + ('`' + suffix + '`' if suffix else '')
    return '`' + tstr.replace('|', '\\|') + '`'


def esc_cell(s):
    return (s or '').replace('|', '\\|').replace('\n', ' ')


def esc_text(s):
    return s


# ---------------------------------------------------------------- categories (ZEngine root)
CATS = OrderedDict()


def cat(title, names):
    CATS[title] = set(names)


cat('Основа', ['Object', 'GameObject', 'Component', 'Behaviour', 'MonoBehaviour', 'Transform', 'AssetObject',
           'ScriptableObject', 'Resources', 'Scene', 'SceneManager', 'SceneLoadOperation', 'SceneReference',
           'LoadSceneMode', 'EntityId', 'TextAsset', 'Space', 'PrimitiveType', 'FindObjectsInactive', 'FindObjectsSortMode'])
cat('Корутины и асинхронные операции', ['Coroutine', 'YieldInstruction', 'WaitForSeconds', 'WaitForSecondsRealtime',
                                          'WaitForEndOfFrame', 'WaitForFixedUpdate', 'WaitUntil', 'WaitWhile', 'AsyncOperation'])
cat('Приложение и система', ['Application', 'Time', 'Debug', 'Screen', 'ScreenCapture', 'Cursor', 'CursorLockMode',
                             'CursorMode', 'PlayerPrefs', 'SystemInfo', 'QualitySettings', 'RuntimeInitializeLoadType'])
cat('Ввод', ['Input', 'KeyCode', 'Gamepad', 'GamepadButton', 'GamepadType', 'Pen', 'Touch', 'TouchPhase', 'TouchType'])
MATH_RE = re.compile(r'^(bool|int|uint|float|double|half)[234](x[234])?$')
cat('Математика и геометрия', [t['name'] for t in types if t['namespace'] == 'ZEngine' and
                               (MATH_RE.match(t['name']) or t['name'] in (
                                   'half', 'quaternion', 'math', 'noise', 'Color', 'Color32',
                                   'Rect', 'Bounds', 'BoundsInt', 'Plane', 'Ray', 'Pose', 'LayerMask', 'Random'))])
cat('Физика 3D и ткань', ['Rigidbody', 'Collider', 'BoxCollider', 'SphereCollider', 'CapsuleCollider', 'MeshCollider',
                          'CharacterController', 'Joint', 'FixedJoint', 'HingeJoint', 'SpringJoint', 'Physics',
                          'RaycastHit', 'RaycastCommand', 'Collision', 'ContactPoint', 'ForceMode',
                          'RigidbodyConstraints', 'QueryTriggerInteraction', 'CollisionFlags'] +
                         [t['name'] for t in types if t['namespace'] == 'ZEngine' and t['name'].startswith('Cloth')])
cat('Физика 2D', [t['name'] for t in types if t['namespace'] == 'ZEngine' and
              (t['name'].endswith('2D') or t['name'] in ('Physics2D',))])
cat('Графика', ['Camera', 'CameraClearFlags', 'AntiAliasingMode', 'Light', 'LightType', 'LightmapBakeType',
            'ReflectionProbe', 'ReflectionProbeRefresh', 'MeshRenderer', 'SkinnedMeshRenderer', 'SpriteRenderer',
            'Sprite', 'SpriteDrawMode', 'Material', 'MaterialPropertyBlock', 'Mesh', 'Texture', 'Texture2D',
            'RenderTexture', 'FilterMode', 'TextureWrapMode', 'Shader', 'ComputeShader', 'ComputeBuffer',
            'Graphics', 'Font', 'ParticleSystem', 'Gizmos', 'GUI', 'GUILayout', 'GUILayoutOption', 'GUIContent'])
cat('Звук', ['AudioSource', 'AudioClip', 'AudioListener', 'AudioMixer', 'AudioReverbZone', 'AudioRolloffMode'])
cat('Анимация', ['Animator', 'AnimationClip', 'AnimationEvent'])
cat('Сетка и тайлы', ['Grid', 'GridLayout', 'Tile', 'TileBase', 'TileKind'])
cat('Атрибуты и инспектор', [t['name'] for t in types if t['namespace'] == 'ZEngine' and
                             (t['name'].endswith('Attribute') or t['name'] in (
                                 'ButtonSizes', 'InfoMessageType', 'IValueDropdownItem',
                                 'ValueDropdownItem<T>', 'ValueDropdownList<T>'))])


def category_of(t):
    if t['namespace'] != 'ZEngine':
        return None
    for title, names in CATS.items():
        if t['name'] in names:
            return title
    return 'Прочее'


# ---------------------------------------------------------------- helpers: kind labels
KIND_RU = {'class': 'класс', 'struct': 'структура', 'enum': 'перечисление', 'interface': 'интерфейс', 'delegate': 'делегат'}


def kind_label(t):
    k = KIND_RU[t['kind']]
    if 'static' in t['modifiers']:
        k = 'статический класс'
    elif 'abstract' in t['modifiers'] and t['kind'] == 'class':
        k = 'абстрактный класс'
    elif t['kind'] == 'class' and t['name'].endswith('Attribute'):
        k = 'атрибут'
    return k


def decl_line(t):
    parts = ['public'] + [m for m in t['modifiers']] + [t['kind']]
    s = ' '.join(parts) + ' ' + t['name']
    inh = []
    if t.get('base'):
        inh.append(t['base'])
    inh += t.get('interfaces', [])
    if t['kind'] == 'enum':
        s = ' '.join(['public', 'enum']) + ' ' + t['name'] + ' : ' + t.get('underlying', 'int')
        if t.get('flags'):
            s = '[Flags]\n' + s
    elif t['kind'] == 'delegate':
        return t.get('delegateSig', s).replace('delegate ', 'public delegate ', 1)
    elif inh:
        s += ' : ' + ', '.join(inh)
    return s


# ---------------------------------------------------------------- member rendering
def get_desc(tdesc, key):
    if not tdesc:
        return ''
    v = tdesc['members'].get(key, '')
    return '' if is_todo(v) else v


def strip_pub(sig):
    return sig[7:] if sig.startswith('public ') else sig


def desc_cell(s):
    return esc_cell(s) if s else '—'


SWIZZLE = re.compile(r'^[xyzw]{2,4}$')


def render_members(t, tdesc, ctx_ns, lines, anchor_names, heading='##'):
    """Append member sections of type t to lines."""
    # constructors
    ctors = t.get('ctors', [])
    if ctors and t['kind'] not in ('enum',):
        lines.append(f'{heading} Конструкторы\n')
        d = get_desc(tdesc, '.ctor')
        lines.append('```csharp')
        for c in ctors:
            lines.append(strip_pub(c['sig']))
        lines.append('```\n')
        if d:
            lines.append(d + '\n')

    # properties; swizzles of the math vectors (xy, zyx, xxyy...) are summarized in one line
    props = t.get('properties', [])
    swizzles = [p for p in props if not p['isStatic'] and SWIZZLE.match(p['name'])]
    if swizzles:
        props = [p for p in props if p not in swizzles]
    for static in (False, True):
        ps = [p for p in props if p['isStatic'] == static]
        if not ps:
            continue
        lines.append(f"{heading} {'Статические свойства' if static else 'Свойства'}\n")
        lines.append('| Свойство | Тип | Доступ | Описание |')
        lines.append('|---|---|---|---|')
        for p in ps:
            acc = p['accessors'].replace(';', '').replace(' ', ', ')
            acc = {'get': 'чтение', 'get, set': 'чтение / запись', 'set': 'запись', 'get, init': 'чтение / init'}.get(acc, acc)
            name = p['display'] if p['name'] == 'this[]' else p['name']
            d = get_desc(tdesc, p['name'])
            if p.get('obsolete') is not None and d and not d.startswith('Устарело'):
                d = 'Устарело: ' + d
            nm = '`' + name.replace('|', '\\|') + '`'
            if 'abstract' in p['mods']:
                nm += ' *(abstract)*'
            elif 'virtual' in p['mods']:
                nm += ' *(virtual)*'
            lines.append(f"| {nm} | {type_md(p['type'], ctx_ns)} | {acc} | {desc_cell(d)} |")
        lines.append('')
    if swizzles:
        comps = sorted({c for p in swizzles for c in p['name']}, key='xyzw'.index)
        lines.append(f"{heading} Свизлы\n")
        lines.append(f"{len(swizzles)} свойств из 2–4 компонент `{''.join(comps)}` в любом порядке и с повторами "
                     f"(`{swizzles[0]['name']}`, `{swizzles[-1]['name']}`…): возвращают вектор того же типа элементов; "
                     "присваивание — для сочетаний без повторов (`v.xz = …`).\n")

    # fields
    fields = t.get('fields', [])
    for static in (False, True):
        fs = [f for f in fields if f['isStatic'] == static]
        if not fs:
            continue
        const = all('const' in f['mods'] for f in fs)
        title = ('Константы' if const else 'Статические поля') if static else 'Поля'
        lines.append(f'{heading} {title}\n')
        if const:
            lines.append('| Константа | Тип | Значение | Описание |')
            lines.append('|---|---|---|---|')
        else:
            lines.append('| Поле | Тип | Описание |')
            lines.append('|---|---|---|')
        for f in fs:
            d = get_desc(tdesc, f['name'])
            ro = ' *(readonly)*' if 'readonly' in f['mods'] else ''
            if const:
                val = f"`{f['value']}`" if f.get('value') is not None else '—'
                lines.append(f"| `{f['name']}` | {type_md(f['type'], ctx_ns)} | {esc_cell(val)} | {desc_cell(d)} |")
            else:
                lines.append(f"| `{f['name']}`{ro} | {type_md(f['type'], ctx_ns)} | {desc_cell(d)} |")
        lines.append('')

    # events
    evs = t.get('events', [])
    if evs:
        lines.append(f'{heading} События\n')
        lines.append('| Событие | Тип | Описание |')
        lines.append('|---|---|---|')
        for e in evs:
            nm = ('static ' if e['isStatic'] else '') + e['name']
            lines.append(f"| `{nm}` | {type_md(e['type'], ctx_ns)} | {desc_cell(get_desc(tdesc, e['name']))} |")
        lines.append('')

    # methods
    SKIP_PLAIN = {'Equals', 'GetHashCode'}
    meths = [m for m in t.get('methods', []) if not m['isOperator']]
    meths = [m for m in meths if not (m['name'] in SKIP_PLAIN and m['sig'].startswith('public override'))
             and not (m['name'] == 'ToString' and m['paramCount'] == 0 and 'override' in m['sig'])]
    for static in (False, True):
        ms = [m for m in meths if m['isStatic'] == static]
        if not ms:
            continue
        names = list(OrderedDict.fromkeys(m['name'] for m in ms))
        lines.append(f"{heading} {'Статические методы' if static else 'Методы'}\n")
        if len(names) > 6:
            lines.append(' · '.join(f"[`{n}`](#{anchor(n, anchor_names)})" for n in names) + '\n')
        for n in names:
            group = [m for m in ms if m['name'] == n]
            lines.append(f'{heading}# {n}\n')
            lines.append('```csharp')
            for m in group:
                lines.append(strip_pub(m['sig']))
            lines.append('```\n')
            d = get_desc(tdesc, n)
            if d:
                if any(m.get('obsolete') is not None for m in group) and not d.startswith('Устарело'):
                    d = 'Устарело: ' + d
                lines.append(d + '\n')

    # operators
    ops = [m for m in t.get('methods', []) if m['isOperator']]
    if ops:
        lines.append(f'{heading} Операторы\n')
        lines.append('| Оператор | Описание |')
        lines.append('|---|---|')
        done = set()
        for m in ops:
            key = 'operator ' + m['name'][3:]
            nm = esc_cell('`' + strip_pub(m['sig']).replace('static ', '', 1) + '`')
            lines.append(f"| {nm} | {desc_cell(get_desc(tdesc, key))} |")
        lines.append('')


def anchor(name, _=None):
    return name.lower()


def render_enum(t, tdesc, lines):
    lines.append('## Значения\n')
    if t.get('flags'):
        lines.append('> Перечисление-набор флагов (`[Flags]`): значения комбинируются оператором `|`.\n')
    lines.append('| Значение | Число | Описание |')
    lines.append('|---|---|---|')
    for v in t['values']:
        val = str(v['value'])
        if t.get('flags') and v['value'] > 9:
            val = f"{v['value']} (0x{v['value']:X})"
        lines.append(f"| `{v['name']}` | {val} | {desc_cell(get_desc(tdesc, v['name']))} |")
    lines.append('')


# ---------------------------------------------------------------- derived types
derived = defaultdict(list)
for t in types:
    if t.get('base'):
        b = resolve(re.sub(r'<.*', '', t['base']), t['namespace'])
        if b is not None:
            derived[b['fullName']].append(t)


def chain(t):
    out = []
    cur = t
    seen_ = set()
    while cur.get('base'):
        b = resolve(re.sub(r'<.*', '', cur['base']), cur['namespace'])
        if b is None or b['fullName'] in seen_:
            out.append((cur['base'], None))
            break
        out.append((b['name'], b))
        seen_.add(b['fullName'])
        cur = b
    return out


# ---------------------------------------------------------------- page for type
def breadcrumb(t):
    ns = t['namespace']
    return f"{link('Home', 'Главная')} › {link(ns_slug(ns), ns)} › **{name_md(t['name'])}**"


def esc_html(s):
    return s.replace('<', '&lt;').replace('>', '&gt;')


def name_md(n):
    return '`' + n + '`' if '<' in n else n


def type_page(t):
    full = t['namespace'] + '.' + t['name']
    tdesc = descs.get(full)
    L = []
    L.append(breadcrumb(t) + '\n')
    L.append(f"# {name_md(t['name'])}\n")
    badges = [kind_label(t)]
    if t.get('obsolete') is not None:
        badges.append('устарел')
    L.append(' · '.join(f'`{b}`' for b in badges) + '\n')
    if tdesc and not is_todo(tdesc['summary']):
        L.append(f"{tdesc['summary']}\n")
    L.append('```csharp')
    L.append(decl_line(t))
    L.append('```\n')

    info = [f"| | |", '|---|---|', f"| **Пространство имён** | {link(ns_slug(t['namespace']), t['namespace'])} |"]
    ch = chain(t)
    if ch:
        parts = [link(b['slug'], b['name']) if b else f'`{n}`' for n, b in ch]
        info.append('| **Наследует** | ' + ' → '.join(parts) + ' |')
    ifs = t.get('interfaces', [])
    if ifs:
        info.append('| **Реализует** | ' + ', '.join(type_md(i, t['namespace']) for i in ifs) + ' |')
    ds = derived.get(t['fullName'], [])
    if ds:
        info.append('| **Наследники** | ' + ', '.join(link(d['slug'], d['name']) for d in sorted(ds, key=lambda x: x['name'])) + ' |')
    atts = [a for a in t.get('attributes', [])]
    if atts:
        info.append('| **Атрибуты** | ' + ', '.join(f'`[{a}]`' for a in atts) + ' |')
    L += info
    L.append('')

    if t.get('obsolete') is not None:
        L.append(f"> **Устарело.** {t['obsolete']}\n".rstrip() + '\n')
    if tdesc and tdesc['remarks'] and not is_todo(tdesc['remarks']):
        L.append('> **Примечание.** ' + tdesc['remarks'] + '\n')

    anchors = {}
    if t['kind'] == 'enum':
        render_enum(t, tdesc, L)
    elif t['kind'] == 'delegate':
        pass
    else:
        render_members(t, tdesc, t['namespace'], L, anchors)

    if t.get('nested'):
        L.append('## Вложенные типы\n')
        for n in t['nested']:
            nd = descs.get(n['fullName'].replace('+', '.'))
            L.append(f"### {name_md(n['name'])}\n")
            if nd and not is_todo(nd['summary']):
                L.append(nd['summary'] + '\n')
            L.append('```csharp')
            L.append(decl_line(n))
            L.append('```\n')
            if n['kind'] == 'enum':
                L.append('| Значение | Число | Описание |')
                L.append('|---|---|---|')
                for v in n['values']:
                    L.append(f"| `{v['name']}` | {v['value']} | {desc_cell(get_desc(nd, v['name']))} |")
                L.append('')
            else:
                tmp = []
                render_members(n, nd, t['namespace'], tmp, anchors, heading='####')
                L += tmp

    if t['kind'] in ('class', 'struct') and ch:
        own = set()
        for k in ('properties', 'fields', 'events', 'methods'):
            for m in t.get(k, []):
                own.add(m['name'])
        inh_lines = []
        for n, b in ch:
            if b is None:
                continue
            names = []
            for k in ('properties', 'fields', 'events', 'methods'):
                for m in b.get(k, []):
                    nm = m['name']
                    if m.get('isOperator') or nm in own or nm in names or nm in ('Equals', 'GetHashCode', 'ToString', 'this[]'):
                        continue
                    names.append(nm)
            if names:
                inh_lines.append(f"- **{link(b['slug'], b['name'])}**: " + ', '.join(f'`{x}`' for x in names))
        if inh_lines:
            L.append('## Унаследованные члены\n')
            L += inh_lines
            L.append('')

    if tdesc and tdesc['examples']:
        L.append('## Примеры\n')
        for title, code in tdesc['examples']:
            if title:
                L.append(f'**{title}**\n')
            L.append('```csharp')
            L.append(code.strip('\n'))
            L.append('```\n')

    L.append('---\n')
    L.append(f"{link(ns_slug(t['namespace']), '← ' + t['namespace'])} · {link('Home', 'Главная')}\n")
    return '\n'.join(L)


# ---------------------------------------------------------------- namespace pages
def summary_of(t):
    d = descs.get(t['namespace'] + '.' + t['name'])
    if d and not is_todo(d['summary']):
        s = d['summary']
        # first sentence only for tables
        m = re.match(r'^(.+?[.!?])(\s|$)', s)
        return esc_cell(m.group(1) if m and len(s) > 140 else s)
    return '—'


def types_table(ts):
    L = ['| Тип | Вид | Описание |', '|---|---|---|']
    for t in sorted(ts, key=lambda x: x['name'].lower()):
        L.append(f"| {link(t['slug'], esc_html(t['name']) if False else t['name'])} | {kind_label(t)} | {summary_of(t)} |")
    L.append('')
    return L


def ns_page(ns):
    ts = [t for t in types if t['namespace'] == ns]
    title, blurb = NS_TITLE[ns]
    L = [f"{link('Home', 'Главная')} › **{ns}**\n", f'# Пространство имён `{ns}`\n', blurb + '\n']
    L.append(f'Типов: **{len(ts)}**.\n')
    L.append('```csharp\nusing ' + ns + ';\n```\n')
    if ns == 'ZEngine':
        for title_, names in CATS.items():
            cts = [t for t in ts if category_of(t) == title_]
            if cts:
                L.append(f'## {title_}\n')
                L += types_table(cts)
        rest = [t for t in ts if category_of(t) == 'Прочее']
        if rest:
            L.append('## Прочее\n')
            L += types_table(rest)
    else:
        groups = OrderedDict([('Классы', []), ('Структуры', []), ('Интерфейсы', []), ('Делегаты', []), ('Перечисления', [])])
        for t in ts:
            g = {'class': 'Классы', 'struct': 'Структуры', 'interface': 'Интерфейсы', 'delegate': 'Делегаты', 'enum': 'Перечисления'}[t['kind']]
            groups[g].append(t)
        for g, lst in groups.items():
            if lst:
                L.append(f'## {g}\n')
                L += types_table(lst)
    L.append('---\n')
    L.append(link('API-Index', 'Алфавитный указатель') + ' · ' + link('Home', 'Главная') + '\n')
    return '\n'.join(L)


def index_page():
    L = [f"{link('Home', 'Главная')} › **Указатель**\n", '# Алфавитный указатель\n',
         f'Все публичные типы API ({len(types)}).\n']
    letters = defaultdict(list)
    for t in types:
        nm = t['name']
        letters[nm[0].upper()].append(t)
    L.append(' · '.join(f'[{c}](#{c.lower()})' for c in sorted(letters)) + '\n')
    for c in sorted(letters):
        L.append(f'## {c}\n')
        L.append('| Тип | Пространство имён | Вид |')
        L.append('|---|---|---|')
        for t in sorted(letters[c], key=lambda x: x['name'].lower()):
            L.append(f"| {link(t['slug'], t['name'])} | `{t['namespace']}` | {kind_label(t)} |")
        L.append('')
    return '\n'.join(L)


# ---------------------------------------------------------------- guides / home / sidebar
GUIDES_DIR = os.path.join(S, 'guides')
guide_files = sorted(glob.glob(os.path.join(GUIDES_DIR, '*.md')))
guide_slugs = {os.path.splitext(os.path.basename(p))[0] for p in guide_files}


by_slug = {t['slug']: t for t in types}


def expand_links(text, ctx_ns='ZEngine'):
    """[[Name]] / [[Name|text]]: guide page, type page or namespace page."""
    parts = re.split(r'(```.*?```)', text, flags=re.S)
    for i in range(0, len(parts), 2):
        def rep(m):
            target, _, label = m.group(1).replace('\\|', '|').partition('|')
            target = target.strip()
            if target in by_slug:
                return link(target, label or by_slug[target]['name'])
            if target in guide_slugs or target == 'Home' or target == 'API-Index':
                return link(target, label or target)
            if target in NS_TITLE:
                return link(ns_slug(target), label or target)
            if target.startswith('API-'):
                return link(target, label or target)
            if '.' in target and target in by_full:
                t = by_full[target]
                return link(t['slug'], label or t['name'])
            t = resolve(target, ctx_ns)
            if t is None:
                print('WARN unresolved link [[' + target + ']]')
                return label or target
            return link(t['slug'], label or t['name'])
        parts[i] = re.sub(r'\[\[((?:(?!\]\]).)+)\]\]', rep, parts[i])
    return ''.join(parts)


def sidebar():
    L = [f"**{link('Home', 'ZEngine Scripting API')}**\n"]
    gtitles = []
    ORDER = ['Guide-Getting-Started', 'Guide-Script-Lifecycle', 'Guide-Serialization', 'Guide-Coroutines',
             'Guide-Physics', 'Guide-Input', 'Guide-UI', 'Guide-Graphics', 'Guide-Assemblies',
             'Guide-Editor-Extensions', 'Guide-Testing', 'Guide-Build', 'Guide-Unity-Differences']
    ordered = sorted([p for p in guide_files if os.path.basename(p) != 'Home.md'],
                     key=lambda p: ORDER.index(os.path.splitext(os.path.basename(p))[0])
                     if os.path.splitext(os.path.basename(p))[0] in ORDER else 999)
    for p in ordered:
        slug = os.path.splitext(os.path.basename(p))[0]
        first = open(p, encoding='utf-8').read().split('\n')[0]
        m = re.match(r'^#\s+(.*)$', first)
        gtitles.append((slug, m.group(1) if m else slug))
    L.append('### Руководства\n')
    for slug, ttl in gtitles:
        L.append(f'- {link(slug, ttl)}')
    L.append('')
    for sec, nss in SECTION_OF_NS:
        L.append(f'### {sec}\n')
        for ns in nss:
            n = len([t for t in types if t['namespace'] == ns])
            L.append(f'- {link(ns_slug(ns), ns.replace("ZEngine.", "").replace("ZEngineEditor.", "Editor.") if ns not in ("ZEngine", "ZEngineEditor") else ns)} ({n})')
        L.append('')
    L.append('### Справка\n')
    L.append(f"- {link('API-Index', 'Алфавитный указатель')}")
    L.append('')
    return '\n'.join(L)


def footer():
    return (f"ZEngine · C# Scripting API · типов в справочнике: {len(types)} · "
            f"сгенерировано автоматически из сборки `ZEngine.dll`\n")


# ---------------------------------------------------------------- main
def write(name, text):
    with open(os.path.join(OUT, name + '.md'), 'w', encoding='utf-8', newline='\n') as f:
        f.write(text.rstrip('\n') + '\n')


os.makedirs(OUT, exist_ok=True)
for fn in os.listdir(OUT):
    if fn.endswith('.md'):
        os.remove(os.path.join(OUT, fn))

for t in types:
    write(t['slug'], type_page(t))
for ns in NS_TITLE:
    if any(t['namespace'] == ns for t in types):
        write(ns_slug(ns), ns_page(ns))
write('API-Index', index_page())
for p in guide_files:
    slug = os.path.splitext(os.path.basename(p))[0]
    txt = open(p, encoding='utf-8').read()
    write(slug, expand_links(txt))
if 'Home' not in guide_slugs:
    write('Home', '# ZEngine\n\n(нет Home.md в guides)\n')
write('_Sidebar', sidebar())
write('_Footer', footer())

# report
missing = defaultdict(int)
total = 0
for t in types:
    full = t['namespace'] + '.' + t['name']
    d = descs.get(full)
    names = set()
    for k in ('ctors',):
        if t.get(k): names.add('.ctor')
    for p in t.get('properties', []):
        if p['isStatic'] or not SWIZZLE.match(p['name']): names.add(p['name'])   # swizzles share one summary line
    for f in t.get('fields', []): names.add(f['name'])
    for e in t.get('events', []): names.add(e['name'])
    for m in t.get('methods', []): names.add('operator ' + m['name'][3:] if m['isOperator'] else m['name'])
    for v in t.get('values', []): names.add(v['name'])
    for n in names:
        total += 1
        if not d or is_todo(d['members'].get(n, '')):
            missing[t['fullName']] += 1
print(f'pages: {len(types)} types, {len(guide_files)} guides; members {total}, undocumented {sum(missing.values())}')
if missing:
    for k, v in sorted(missing.items(), key=lambda kv: -kv[1])[:15]:
        print('  undocumented', k, v)
