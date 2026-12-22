# Графика, шейдеры, звук, анимация

## Камера и экранные координаты

Экранные координаты — пиксели игрового экрана с началом в **левом нижнем углу** (как `Input.mousePosition`),
`z` — расстояние от плоскости камеры вдоль её оси. Координаты вьюпорта — `0..1`. Луч `ScreenPointToRay`
начинается на ближней плоскости. Матрицы камеры следуют соглашениям OpenGL (камера смотрит в −Z, глубина клипа −1..1).

```csharp
using ZEngine;

public class ClickToMove : MonoBehaviour
{
    void Update()
    {
        Camera cam = Camera.main!;
        float3 screen = cam.WorldToScreenPoint(transform.position);   // мир → экран
        if (Input.GetMouseButtonDown(0))
        {
            Ray ray = cam.ScreenPointToRay(Input.mousePosition);
            if (Physics.Raycast(ray, out RaycastHit hit)) transform.position = hit.point;
        }
    }
}
```

См. [[Camera]], [[Light]], [[MeshRenderer]].

## Материалы и шейдеры

**Create → Shader → Unlit / Lit / Compute Shader** создаёт шаблон. Формат `.shader`: блок `Properties`, состояния
(`Cull`, `ZWrite`, `ZTest`, `Blend`), одна HLSL-программа между `HLSLPROGRAM` и `ENDHLSL`, `#include "ZEngine.hlsl"`.

```hlsl
Shader "Custom/Glow"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Texture", 2D) = "white" {}
    _Power ("Power", Range(0, 4)) = 1
}
Cull Back        // Off | Front | Back;  ZWrite On|Off;  ZTest LEqual|Always;  Blend Off|Alpha|Additive|Premultiplied
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#include "ZEngine.hlsl"            // ZEngineObjectToClip, ZEngineLit, ZEnginePBR, ZEngineApplyFog, _Time, tint, ...
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); o.uv = TRANSFORM_TEX(v.uv, _MainTex); return o; }
float4 frag(V2F i) : SV_Target {
    float4 c = _MainTex.Sample(sampler_MainTex, i.uv) * _Color;
#ifdef GLOW_ON
    c.rgb *= _Power;
#endif
    return float4(ToLinear(c.rgb), c.a);
}
ENDHLSL
```

Освещение в `ZEngine.hlsl`: `ZEnginePBR(albedo, metallic, roughness, ao, specularScale, N, wpos)` — физически основанная
модель с тенями направленного, spot и point света; `ZEngineLit(albedo, N, wpos, specular, shininess)` — прежняя
сигнатура; туман — отдельно через `ZEngineApplyFog`.

Из C#:

```csharp
using ZEngine;

public class GlowControl : MonoBehaviour
{
    void Start()
    {
        var mr = GetComponent<MeshRenderer>()!;
        var block = new MaterialPropertyBlock();       // значения только для этого объекта
        mr.SetPropertyBlock(block);
        mr.EnableKeyword("GLOW_ON");
        Shader.EnableKeyword("GLOW_ON");               // глобально
        Shader.SetGlobalFloat("_Wind", 1f);
    }
}
```

### Вычислительные шейдеры

```csharp
using ZEngine;

public class Particles : MonoBehaviour
{
    ComputeBuffer? buffer;
    readonly float[] results = new float[1024 * 4];

    void Start()
    {
        var cs = ComputeShader.Find("Assets/Shaders/Particles.compute");
        int k = cs.FindKernel("CSMain");
        buffer = new ComputeBuffer(1024, sizeof(float) * 4);
        cs.SetBuffer(k, "Result", buffer);
        cs.SetFloat("time", Time.time);
        cs.Dispatch(k, 1024 / 64, 1, 1);
        buffer.GetData(results);
    }

    void OnDestroy() => buffer?.Release();
}
```

> `ComputeBuffer` требует GPU-устройство (в batch mode недоступен) и освобождается вызовом `Release()`/`Dispose()`. В веб-сборках чтение синхронным `GetData` недоступно — используйте [[Rendering-AsyncGPUReadback|AsyncGPUReadback]].

## Звук

* Микшер проекта (**Create → Audio Mixer**, **Project Settings → Audio**): группы, эффекты, снапшоты.
  `AudioMixer.TransitionToSnapshot("Paused", 0.5f)`, `AudioMixer.SetFloat("MusicCutoff", 800)` (экспортированный
  параметр) или ключ вида `"Music.volume"` / `"Music.0.cutoff"`.
* [[AudioSource]]: `rolloffMode` (Logarithmic/Linear/Custom), `dopplerLevel`, `priority` (0 — важнее; сверх лимита
  голосов источники звучат беззвучно), `mute`. [[AudioReverbZone]] добавляет реверберацию, пока слушатель внутри зоны.

## Анимация

`.anim` — клип со свойствами, меняющимися во времени; `.controller` — конечный автомат из состояний, параметров
(Float / Int / Bool / Trigger) и переходов. Окна **Animation** и **Animator** открываются из меню Window.

```csharp
using ZEngine;

public class HeroAnimation : MonoBehaviour
{
    Animator anim = null!;
    void Start() => anim = GetComponent<Animator>()!;

    void Update()
    {
        anim.SetFloat("speed", math.abs(Input.GetAxis("Vertical")));
        if (Input.GetKeyDown(KeyCode.Space)) anim.SetTrigger("jump");
        anim.SetLayerWeight(1, 0.5f);                  // слои
        anim.Play("Wave", 1, 0);
    }
}
```

* Контроллер содержит базовый слой и дополнительные: вес, маска (пути объектов), Override/Additive.
* Состояние играет клип или дерево смешивания: 1D (параметр и пороги) или 2D Freeform (два параметра и точки).
* События клипа вызывают метод с указанным именем у скриптов объекта; параметр метода — [[AnimationEvent]],
  `string`, `float`, `int` или без параметра.
* Без Timeline: `PlayableGraph` — см. [[ZEngine.Playables]] и [[ZEngine.Animations]].

## Прочее

* **Частицы**: GameObject → Particle System; из скрипта — `Play()`, `Stop()`, `Emit(n)`, `emissionRate`, `startColor`
  ([[ParticleSystem]]).
* **Тайлмапы**: [[ZEngine.Tilemaps]]. Ячейки слоя хранятся в пространстве его объекта.
* **Навигация**: [[ZEngine.AI]]; **Timeline**: [[ZEngine.Timeline]].
* **Постобработка**: компонент `PostProcess` (и [[Rendering-Volume|Volume]]) — экспозиция, тонмаппинг (`AgX` по умолчанию, `ACES Fitted`, `Reinhard`), 6-уровневая пирамида bloom с подавлением Karis, SSAO, SSR с размытием, SSRTGI, экранные контактные тени, виньетка, искажение линзы, цвет; сглаживание `Off`/`FXAA`/`SMAA`/`FastTAA`/`TAA` (FSR 3.1).
* **Экран и курсор**: `Screen.fullScreenMode` ([[FullScreenMode]]), `Screen.resolutions` ([[Resolution]]), `Cursor.lockState`.
* **Профилирование**: [[ZEngine.Profiling]] (`Profiler`, `ProfilerMarker`, `ProfilerRecorder`, `CustomSampler`).

```csharp
using ZEngine;

public class Settings : MonoBehaviour
{
    void Start()
    {
        Application.targetFrameRate = 144;
        Cursor.lockState = CursorLockMode.Locked;
        Cursor.visible = false;
        int best = PlayerPrefs.GetInt("best", 0);
        Debug.DrawRay(transform.position, transform.forward * 5f, Color.green, 2f);
    }
}
```
