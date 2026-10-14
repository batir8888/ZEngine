import json, os, sys
S = os.path.dirname(os.path.abspath(__file__))
d = json.load(open(os.path.join(S, 'api.json'), encoding='utf-8'))

CORE = ['Object','GameObject','Component','Behaviour','MonoBehaviour','Transform','Coroutine','YieldInstruction','WaitForSeconds',
 'WaitForEndOfFrame','WaitForFixedUpdate','WaitUntil','WaitWhile','AsyncOperation','AssetObject','Scene','SceneManager','Application',
 'Time','Debug','Screen','Cursor','CursorLockMode','PlayerPrefs','SystemInfo','QualitySettings','Input','KeyCode','Gamepad','GamepadButton',
 'Pen','Touch','TouchPhase','TouchType','Space','PrimitiveType','FindObjectsInactive','FindObjectsSortMode','RuntimeInitializeLoadType',
 'TextAsset']
ATTR_SUFFIX = 'Attribute'
MATH = ['Vector2','Vector3','Vector4','Vector2Int','Vector3Int','Quaternion','Matrix4x4','Mathf','Color','Color32','Rect','Bounds','BoundsInt',
 'Plane','Ray','Pose','LayerMask','Random']
PHYS = ['Rigidbody','Collider','BoxCollider','SphereCollider','CapsuleCollider','MeshCollider','CharacterController','Joint','FixedJoint',
 'HingeJoint','SpringJoint','Physics','RaycastHit','RaycastCommand','Collision','ContactPoint','ForceMode','RigidbodyConstraints',
 'QueryTriggerInteraction','CollisionFlags','Physics2D','Rigidbody2D','Collider2D','BoxCollider2D','CircleCollider2D','CapsuleCollider2D',
 'PolygonCollider2D','EdgeCollider2D','CompositeCollider2D','PointsCollider2D','Collision2D','ContactPoint2D','RaycastHit2D','Joint2D',
 'DistanceJoint2D','FixedJoint2D','HingeJoint2D','SliderJoint2D','SpringJoint2D','WheelJoint2D','JointAngleLimits2D','JointMotor2D',
 'AreaEffector2D','BuoyancyEffector2D','PlatformEffector2D','PointEffector2D','SurfaceEffector2D','ForceMode2D','RigidbodyType2D',
 'CollisionDetectionMode2D','CapsuleDirection2D']
RENDER = ['Camera','Light','LightType','MeshRenderer','Material','MaterialPropertyBlock','Mesh','Texture2D','FilterMode','TextureWrapMode','Shader',
 'ComputeShader','ComputeBuffer','ParticleSystem','Animator','AnimationClip','AnimationEvent','AudioSource','AudioListener','AudioMixer',
 'AudioReverbZone','AudioRolloffMode','Gizmos','GUI','GUILayout','GUILayoutOption','GUIContent','Tile','TileBase','TileKind','Grid','GridLayout']
ATTRS = [t['name'] for t in d if t['namespace']=='PrismEngine' and t['name'].endswith('Attribute')]

groups = {
 'core': [('PrismEngine', n) for n in CORE + ATTRS if n not in ()],
 'math': [('PrismEngine', n) for n in MATH],
 'physics': [('PrismEngine', n) for n in PHYS],
 'render': [('PrismEngine', n) for n in RENDER] + [('PrismEngine.Tilemaps', t['name']) for t in d if t['namespace']=='PrismEngine.Tilemaps'],
}
subs = ['PrismEngine.AI','PrismEngine.Animations','PrismEngine.Audio','PrismEngine.Playables','PrismEngine.Timeline','PrismEngine.Build',
        'PrismEngine.Testing','PrismEngine.Networking','PrismEngine.InputSystem','PrismEngine.Scripting.LifecycleManagement','PrismEngine.UI']
groups['modules'] = [(t['namespace'], t['name']) for t in d if t['namespace'] in subs]
groups['uielements'] = [(t['namespace'], t['name']) for t in d if t['namespace']=='PrismEngine.UIElements']
groups['editor'] = [(t['namespace'], t['name']) for t in d if t['namespace'].startswith('PrismEditor')]

assigned = set()
for g, lst in groups.items():
    assigned.update(lst)
allk = {(t['namespace'], t['name']) for t in d}
missing = allk - assigned
if missing:
    print('UNASSIGNED', sorted(missing))
extra = assigned - allk
if extra:
    print('NOT FOUND', sorted(extra))
    sys.exit(1)

# duplicate check
from collections import Counter
c = Counter(k for l in groups.values() for k in l)
print('dups', [k for k, v in c.items() if v > 1])

idx = {(t['namespace'], t['name']): t for t in d}
os.makedirs(os.path.join(S, 'desc_new'), exist_ok=True)
for g, lst in groups.items():
    out = []
    ntypes = 0; nmem = 0
    for k in lst:
        t = idx[k]
        ntypes += 1
        out.append(f"@@ {t['fullName'] if '`' not in t['fullName'] else t['namespace']+'.'+t['name']}")
        decl = ' '.join(t['modifiers'] + [t['kind']]) + ' ' + t['name']
        if t.get('base'): decl += ' : ' + t['base']
        out.append(f"# {decl}")
        out.append("summary: TODO")
        out.append("members:")
        seen = {}
        def add(name, sig):
            seen.setdefault(name, []).append(sig)
        for c_ in t.get('ctors', []): add('.ctor', c_['sig'])
        for f in t.get('fields', []): add(f['name'], f"{f['mods']} {f['type']} {f['name']}" + (f" = {f['value']}" if f.get('value') else ''))
        for p in t.get('properties', []): add(p['name'] if p['name'] != 'this[]' else 'this[]', f"{p['mods']} {p['type']} {p['display']} {{ {p['accessors']} }}")
        for e in t.get('events', []): add(e['name'], f"{e['mods']} event {e['type']} {e['name']}")
        for m in t.get('methods', []): add(('operator ' + m['name'][3:]) if m['isOperator'] else m['name'], m['sig'])
        for v in t.get('values', []): add(v['name'], f"{v['name']} = {v['value']}")
        for name, sigs in seen.items():
            for s in sigs: out.append('# ' + s)
            out.append(f"{name}: TODO")
            nmem += 1
        out.append('')
        # nested
        for n in t.get('nested', []):
            out.append(f"@@ {n['fullName'].replace('+','.')}")
            out.append(f"# NESTED {n['kind']} {n['name']}")
            out.append("summary: TODO")
            out.append("members:")
            for v in n.get('values', []): out.append(f"{v['name']}: TODO"); nmem += 1
            for f in n.get('fields', []): out.append(f"{f['name']}: TODO"); nmem += 1
            for p in n.get('properties', []): out.append(f"{p['name']}: TODO"); nmem += 1
            for m in sorted({m['name'] for m in n.get('methods', [])}): out.append(f"{m}: TODO"); nmem += 1
            out.append('')
    open(os.path.join(S, 'desc_new', f'{g}.md'), 'w', encoding='utf-8').write('\n'.join(out))
    print(g, ntypes, 'types', nmem, 'members')
