@@ ZEngine.float2
# struct float2
summary: Двумерный вектор с компонентами `float` (`x`, `y`): точка или направление на плоскости, координаты 2D-физики (`Rigidbody2D.position`, `velocity`), UI (`RectTransform.anchoredPosition`) и текстурные координаты. Замена `Vector2` из Unity, совпадает с `float2` из Unity.Mathematics.
remarks: Все операторы покомпонентные: `a * b` перемножает компоненты (в Unity — `Vector2.Scale`), есть `/`, `%`, `++`, `--`, а число неявно превращается в вектор (`v + 1f` прибавляет к обеим компонентам, `float2 v = 0f`). Сравнения `==`, `!=`, `<`, `<=`, `>`, `>=` тоже покомпонентные и возвращают `bool2`, поэтому условие пишется как `if (math.all(a == b))`; сравнение точное, без допуска, который был у `Vector2 ==`. Методов и свойств вроде `magnitude` у вектора нет — функции живут в `math`: `math.length(v)` (`magnitude`), `math.lengthsq(v)` (`sqrMagnitude`), `math.normalizesafe(v)` (`normalized`; `math.normalize` нулевого вектора даёт NaN), `math.dot`, `math.distance`, `math.lerp(a, b, math.saturate(t))` (`Vector2.Lerp` зажимал `t`, `math.lerp` — нет), `math.movetowards`, `math.smoothdamp(…, Time.deltaTime)`, `math.clamplength` (`ClampMagnitude`), `math.perpendicular`, `math.reflect`, `math.angle` и `math.signedangle` (радианы). Констант направлений нет: `new float2(0f, 1f)` вместо `Vector2.up`, `new float2(1f)` вместо `Vector2.one`, `float2.zero` есть. Неявного преобразования `float3` → `float2` нет: позицию на плоскости берите свизлом `transform.position.xy`, обратно — `new float3(p, 0f)`. Свизлы (`v.yx`, `v.xxyy`) возвращают вектор из переставленных компонент. `int2`, `uint2`, `half2` и число неявно превращаются в `float2`, `double2` и `bool2` — явно.
example: Движение по плоскости и плавное следование
```csharp
using ZEngine;

public class TopDownMover : MonoBehaviour
{
    public float speed = 4f;
    public float2 target;
    float2 velocity;

    void Update()
    {
        // Ввод по осям; clamplength не даёт ускоряться по диагонали.
        var input = new float2(Input.GetAxis("Horizontal"), Input.GetAxis("Vertical"));
        input = math.clamplength(input, 1f);

        float2 pos = transform.position.xy;          // свизл: z отбрасывается
        pos += input * (speed * Time.deltaTime);

        // Плавно подтягиваем объект к цели за ~0.3 с; время кадра передаётся явно.
        pos = math.smoothdamp(pos, target, ref velocity, 0.3f, Time.deltaTime);
        transform.position = new float3(pos, 0f);    // обратно в 3D: z = 0

        // Спрайт смотрит по направлению движения; atan2 даёт радианы, eulerAngles ждёт градусы.
        if (math.lengthsq(input) > 0.01f)
            transform.eulerAngles = new float3(0f, 0f, math.degrees(math.atan2(input.y, input.x)));
    }
}
```
members:
# public float2(float x, float y)
# public float2(float v)
# public float2(int2 v)
.ctor: Создаёт вектор: `float2(x, y)`, копию `float2(xy)`, одно число во все компоненты `float2(v)`, а также из `int`/`int2`, `uint`/`uint2`, `half`/`half2`, `double`/`double2` и `bool`/`bool2` (`true` → `1`, `false` → `0`) с преобразованием каждой компоненты.
# public float x
x: X-компонента.
# public float y
y: Y-компонента.
# public static readonly float2 zero
zero: Вектор `(0, 0)` (статическое поле только для чтения).
# public float this[int index] { get; set; }
this[]: Компонента по индексу: `0` — `x`, `1` — `y`; другой индекс вызывает `ArgumentException`.
# public static implicit operator float2(float v)
# public static implicit operator float2(int2 v)
operator Implicit: Неявные преобразования в `float2`: из числа `float` (во все компоненты), из `int`/`int2`, `uint`/`uint2`, `half`/`half2`.
# public static explicit operator float2(double2 v)
operator Explicit: Явные преобразования в `float2`: из `double`/`double2` (с потерей точности) и `bool`/`bool2` (`true` → `1`).
# public static float2 operator *(float2 lhs, float2 rhs)
# public static float2 operator *(float2 lhs, float rhs)
operator Multiply: Покомпонентное произведение (`Vector2.Scale` в Unity); один из операндов может быть числом — тогда это масштабирование (`v * 2f`, `2f * v`).
# public static float2 operator +(float2 lhs, float2 rhs)
operator Addition: Покомпонентная сумма; число прибавляется к каждой компоненте.
# public static float2 operator -(float2 lhs, float2 rhs)
operator Subtraction: Покомпонентная разность; можно вычитать число или вычитать вектор из числа.
# public static float2 operator /(float2 lhs, float2 rhs)
operator Division: Покомпонентное деление; деление на число делит каждую компоненту, `1f / v` — обратные значения компонент.
# public static float2 operator %(float2 lhs, float2 rhs)
operator Modulus: Покомпонентный остаток от деления, как оператор `%` у `float` (знак делимого); для остатка «по кругу» — `math.repeat` или `math.frac`.
# public static float2 operator ++(float2 val)
operator Increment: Прибавляет `1` к каждой компоненте.
# public static float2 operator --(float2 val)
operator Decrement: Вычитает `1` из каждой компоненты.
# public static bool2 operator <(float2 lhs, float2 rhs)
operator LessThan: Покомпонентное сравнение `<`, результат — `bool2`; проверка «все/хотя бы одна» — `math.all(a < b)`, `math.any(a < b)`.
# public static bool2 operator <=(float2 lhs, float2 rhs)
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool2`.
# public static bool2 operator >(float2 lhs, float2 rhs)
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool2`.
# public static bool2 operator >=(float2 lhs, float2 rhs)
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool2`.
# public static float2 operator -(float2 val)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static float2 operator +(float2 val)
operator UnaryPlus: Возвращает вектор без изменений.
# public static bool2 operator ==(float2 lhs, float2 rhs)
operator Equality: Точное покомпонентное сравнение, результат — `bool2` (не `bool`): в условии пишите `math.all(a == b)`. Сравнение с допуском — `math.distancesq(a, b) < 1e-10f`.
# public static bool2 operator !=(float2 lhs, float2 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool2`; «отличаются хотя бы в одной компоненте» — `math.any(a != b)`.
# public readonly bool Equals(float2 rhs)
Equals: Точное сравнение всех компонент с результатом `bool`; подходит для словарей и `HashSet`.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
# public readonly string ToString(string format, IFormatProvider formatProvider)
ToString: Строка вида `float2(1f, 2f)` с инвариантной культурой; вторая перегрузка форматирует компоненты заданным форматом и провайдером.

@@ ZEngine.float3
# struct float3
summary: Трёхмерный вектор с компонентами `float` (`x`, `y`, `z`): позиции, направления, скорости, масштабы (`Transform.position`, `localScale`, `Rigidbody.velocity`, `RaycastHit.point`). Замена `Vector3` из Unity, совпадает с `float3` из Unity.Mathematics. Система координат левосторонняя: `+Y` — вверх, `+Z` — вперёд, `+X` — вправо.
remarks: Операторы покомпонентные: `a * b` перемножает компоненты (в Unity — `Vector3.Scale`), есть `/`, `%`, `++`, `--`, а число неявно превращается в вектор (`float3 one = 1f`). Сравнения `==`, `!=`, `<`… возвращают `bool3`; условие — `math.all(a == b)` или `math.any(a > limit)`; `==` точное, без допуска `Vector3 ==`. Методы `Vector3` переехали в `math`: `Vector3.up/down/forward/back/left/right` → `math.up()`, `math.down()`, `math.forward()`, `math.back()`, `math.left()`, `math.right()`; `Vector3.one` → `new float3(1f)`; `magnitude`/`sqrMagnitude` → `math.length`/`math.lengthsq`; `normalized` → `math.normalizesafe` (нулевой вектор остаётся нулевым; `math.normalize` даёт NaN); `Dot`, `Cross`, `Distance`, `Min`, `Max` → `math.dot`, `math.cross`, `math.distance`, `math.min`, `math.max`; `Lerp(a, b, t)` → `math.lerp(a, b, math.saturate(t))`, `LerpUnclamped` → `math.lerp`; `MoveTowards` → `math.movetowards`; `SmoothDamp` → `math.smoothdamp(…, Time.deltaTime)`; `Angle`/`SignedAngle` → `math.angle`/`math.signedangle` в радианах (для градусов — `math.degrees`); `Slerp`, `RotateTowards` → `math.slerp`, `math.rotatetowards` (радианы); `ClampMagnitude` → `math.clamplength`; `Project`, `ProjectOnPlane`, `Reflect`, `OrthoNormalize` → `math.projectsafe`, `math.projectonplane`, `math.reflect`, `math.orthonormalize`. Поворот вектора кватернионом — `math.mul(q, v)`, преобразование точки матрицей — `math.transform(m, p)`. Преобразования: `int3`, `uint3`, `half3` и число превращаются в `float3` неявно, `double3` и `bool3` — явно; `float3` → `float2` — свизл `v.xy` (или `v.xz` для плоскости земли), `float3` → `float4` — `new float4(v, 1f)` для точки и `new float4(v, 0f)` для направления.
example: Движение к цели и угол до неё
```csharp
using ZEngine;

public class Chase : MonoBehaviour
{
    public Transform target;
    public float speed = 3f;
    public float stopDistance = 1.5f;
    float3 velocity;

    void Update()
    {
        float3 toTarget = target.position - transform.position;
        float distance = math.length(toTarget);
        if (distance > stopDistance)
        {
            // Равномерное движение с ограничением шага, не перелетая цель.
            transform.position = math.movetowards(transform.position, target.position, speed * Time.deltaTime);
        }
        // Угол между направлением взгляда и целью: math.angle возвращает радианы.
        float degrees = math.degrees(math.angle(transform.forward, toTarget));
        Debug.Log($"до цели {distance:0.0} м, угол {degrees:0}°");
    }

    void LateUpdate()
    {
        // Плавное следование за точкой над целью.
        float3 goal = target.position + math.up() * 2f;
        transform.position = math.smoothdamp(transform.position, goal, ref velocity, 0.25f, Time.deltaTime);
    }
}
```
example: Скольжение вдоль поверхности
```csharp
using ZEngine;

public static class Slide
{
    // Составляющая скорости вдоль поверхности (без движения в неё).
    public static float3 AlongSurface(float3 velocity, float3 surfaceNormal)
        => math.projectonplane(velocity, surfaceNormal);

    // Отскок: reflect ждёт единичную нормаль.
    public static float3 Bounce(float3 velocity, float3 surfaceNormal, float restitution)
        => math.reflect(velocity, math.normalizesafe(surfaceNormal)) * restitution;

    // Покомпонентное произведение: скорость, ослабленная по осям по-разному.
    public static float3 Damp(float3 velocity) => velocity * new float3(0.9f, 1f, 0.9f);
}
```
members:
# public float3(float x, float y, float z)
# public float3(float2 xy, float z)
# public float3(float v)
.ctor: Создаёт вектор: `float3(x, y, z)`, из частей `float3(float2 xy, z)` и `float3(x, float2 yz)`, копию, одно число во все компоненты `float3(v)`, а также из `int`/`int3`, `uint`/`uint3`, `half`/`half3`, `double`/`double3` и `bool`/`bool3` (`true` → `1`) с преобразованием каждой компоненты.
# public float x
x: X-компонента (вправо).
# public float y
y: Y-компонента (вверх).
# public float z
z: Z-компонента (вперёд).
# public static readonly float3 zero
zero: Вектор `(0, 0, 0)` (статическое поле только для чтения).
# public float this[int index] { get; set; }
this[]: Компонента по индексу: `0` — `x`, `1` — `y`, `2` — `z`; другой индекс вызывает `ArgumentException`.
# public static implicit operator float3(float v)
# public static implicit operator float3(int3 v)
operator Implicit: Неявные преобразования в `float3`: из числа `float` (во все компоненты), из `int`/`int3`, `uint`/`uint3`, `half`/`half3`.
# public static explicit operator float3(double3 v)
operator Explicit: Явные преобразования в `float3`: из `double`/`double3` (с потерей точности) и `bool`/`bool3` (`true` → `1`).
# public static float3 operator *(float3 lhs, float3 rhs)
# public static float3 operator *(float3 lhs, float rhs)
operator Multiply: Покомпонентное произведение (`Vector3.Scale` в Unity); один из операндов может быть числом — тогда это масштабирование. Векторное произведение — `math.cross`, скалярное — `math.dot`.
# public static float3 operator +(float3 lhs, float3 rhs)
operator Addition: Покомпонентная сумма; число прибавляется к каждой компоненте.
# public static float3 operator -(float3 lhs, float3 rhs)
operator Subtraction: Покомпонентная разность; можно вычитать число или вычитать вектор из числа.
# public static float3 operator /(float3 lhs, float3 rhs)
operator Division: Покомпонентное деление; деление на число делит каждую компоненту.
# public static float3 operator %(float3 lhs, float3 rhs)
operator Modulus: Покомпонентный остаток от деления, как `%` у `float` (знак делимого).
# public static float3 operator ++(float3 val)
operator Increment: Прибавляет `1` к каждой компоненте.
# public static float3 operator --(float3 val)
operator Decrement: Вычитает `1` из каждой компоненты.
# public static bool3 operator <(float3 lhs, float3 rhs)
operator LessThan: Покомпонентное сравнение `<`, результат — `bool3` (`math.all`/`math.any` сводят его к `bool`).
# public static bool3 operator <=(float3 lhs, float3 rhs)
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool3`.
# public static bool3 operator >(float3 lhs, float3 rhs)
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool3`.
# public static bool3 operator >=(float3 lhs, float3 rhs)
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool3`.
# public static float3 operator -(float3 val)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static float3 operator +(float3 val)
operator UnaryPlus: Возвращает вектор без изменений.
# public static bool3 operator ==(float3 lhs, float3 rhs)
operator Equality: Точное покомпонентное сравнение, результат — `bool3` (не `bool`): в условии пишите `math.all(a == b)`. Близость точек проверяйте через `math.distancesq(a, b) < eps * eps`.
# public static bool3 operator !=(float3 lhs, float3 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool3`; «отличаются хотя бы в одной компоненте» — `math.any(a != b)`.
# public readonly bool Equals(float3 rhs)
Equals: Точное сравнение всех компонент с результатом `bool`; подходит для словарей и `HashSet`.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
# public readonly string ToString(string format, IFormatProvider formatProvider)
ToString: Строка вида `float3(1f, 2f, 3f)` с инвариантной культурой; вторая перегрузка форматирует компоненты заданным форматом и провайдером (`v.ToString("0.00", null)`).

@@ ZEngine.float4
# struct float4
summary: Четырёхмерный вектор с компонентами `float` (`x`, `y`, `z`, `w`): однородные координаты (`w = 1` — точка, `w = 0` — направление), параметры шейдеров (`MaterialPropertyBlock.SetVector`, `Shader.SetGlobalVector`), цвет как вектор, столбцы матрицы `float4x4`. Замена `Vector4` из Unity.
remarks: Операторы и сравнения покомпонентные, как у `float3`: `==` возвращает `bool4`, `a * b` перемножает компоненты. Из частей вектор собирается конструкторами `float4(float3 xyz, w)`, `float4(float2 xy, float2 zw)` и т. п.; неявных `Vector3` → `Vector4` и обратно больше нет — пишите `new float4(v, 0f)` и `v4.xyz`. `Color` превращается в `float4` и обратно неявно (`r, g, b, a` ↔ `x, y, z, w`). Матрица умножается на вектор функцией `math.mul(m, v)`; `quaternion` хранит компоненты в поле `float4 value` и неявно создаётся из `float4`. `int4`, `uint4`, `half4` и число превращаются в `float4` неявно, `double4` и `bool4` — явно.
example: Параметр шейдера и однородные координаты
```csharp
using ZEngine;

public class WindParams : MonoBehaviour
{
    public float3 direction = new float3(1f, 0f, 0.3f);
    public float strength = 0.5f;
    MeshRenderer rend;
    MaterialPropertyBlock block;

    void Start()
    {
        rend = GetComponent<MeshRenderer>();
        block = new MaterialPropertyBlock();
    }

    void Update()
    {
        // xyz — направление, w — сила: четыре числа в одном параметре шейдера.
        var wind = new float4(math.normalizesafe(direction), strength);
        block.SetVector("_Wind", wind);
        rend.SetPropertyBlock(block);

        // w = 1 — точка (перенос учитывается), w = 0 — направление.
        float4x4 m = transform.localToWorldMatrix;
        float3 tip = math.mul(m, new float4(0f, 1f, 0f, 1f)).xyz;
        float3 up = math.mul(m, new float4(0f, 1f, 0f, 0f)).xyz;
        Debug.DrawRay(tip, up, Color.cyan);

        // Color и float4 превращаются друг в друга неявно.
        float4 c = Color.yellow;
        rend.color = math.lerp(c, new float4(1f), 0.5f);   // половина пути к белому
    }
}
```
members:
# public float4(float x, float y, float z, float w)
# public float4(float3 xyz, float w)
# public float4(float v)
.ctor: Создаёт вектор: `float4(x, y, z, w)`, из частей (`float4(float3 xyz, w)`, `float4(float2 xy, float2 zw)`, `float4(x, float3 yzw)` и другие сочетания), копию, одно число во все компоненты, а также из `int`/`int4`, `uint`/`uint4`, `half`/`half4`, `double`/`double4` и `bool`/`bool4`.
# public float x
x: X-компонента.
# public float y
y: Y-компонента.
# public float z
z: Z-компонента.
# public float w
w: W-компонента (в однородных координатах `1` у точки и `0` у направления).
# public static readonly float4 zero
zero: Вектор `(0, 0, 0, 0)` (статическое поле только для чтения).
# public float this[int index] { get; set; }
this[]: Компонента по индексу `0..3` (`x`, `y`, `z`, `w`); другой индекс вызывает `ArgumentException`.
# public static implicit operator float4(float v)
operator Implicit: Неявные преобразования в `float4`: из числа `float` (во все компоненты), из `int`/`int4`, `uint`/`uint4`, `half`/`half4`. Преобразования `Color` ↔ `float4` объявлены в `Color`.
# public static explicit operator float4(double4 v)
operator Explicit: Явные преобразования в `float4`: из `double`/`double4` и `bool`/`bool4`.
# public static float4 operator *(float4 lhs, float4 rhs)
operator Multiply: Покомпонентное произведение; один из операндов может быть числом. Произведение матрицы на вектор — `math.mul(m, v)`.
# public static float4 operator +(float4 lhs, float4 rhs)
operator Addition: Покомпонентная сумма; число прибавляется к каждой компоненте.
# public static float4 operator -(float4 lhs, float4 rhs)
operator Subtraction: Покомпонентная разность; можно вычитать число или вычитать вектор из числа.
# public static float4 operator /(float4 lhs, float4 rhs)
operator Division: Покомпонентное деление; деление на число делит каждую компоненту.
# public static float4 operator %(float4 lhs, float4 rhs)
operator Modulus: Покомпонентный остаток от деления, как `%` у `float`.
# public static float4 operator ++(float4 val)
operator Increment: Прибавляет `1` к каждой компоненте.
# public static float4 operator --(float4 val)
operator Decrement: Вычитает `1` из каждой компоненты.
# public static bool4 operator <(float4 lhs, float4 rhs)
operator LessThan: Покомпонентное сравнение `<`, результат — `bool4`.
# public static bool4 operator <=(float4 lhs, float4 rhs)
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool4`.
# public static bool4 operator >(float4 lhs, float4 rhs)
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool4`.
# public static bool4 operator >=(float4 lhs, float4 rhs)
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool4`.
# public static float4 operator -(float4 val)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static float4 operator +(float4 val)
operator UnaryPlus: Возвращает вектор без изменений.
# public static bool4 operator ==(float4 lhs, float4 rhs)
operator Equality: Точное покомпонентное сравнение, результат — `bool4`; в условии — `math.all(a == b)`.
# public static bool4 operator !=(float4 lhs, float4 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool4`; в условии — `math.any(a != b)`.
# public readonly bool Equals(float4 rhs)
Equals: Точное сравнение всех компонент с результатом `bool`.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
# public readonly string ToString(string format, IFormatProvider formatProvider)
ToString: Строка вида `float4(1f, 2f, 3f, 4f)` с инвариантной культурой; вторая перегрузка форматирует компоненты заданным форматом и провайдером.

@@ ZEngine.int2
# struct int2
summary: Двумерный вектор с компонентами `int`: клетки сетки, координаты пикселей и тайлов, размеры в клетках. Замена `Vector2Int` из Unity.
remarks: Операторы покомпонентные: `+ - * / %` (деление целочисленное, с отбрасыванием дробной части к нулю, как у `int`), побитовые `& | ^ ~` и сдвиги `<< >>`; число неявно превращается в вектор (`cell + 1`). Сравнения возвращают `bool2` — в условии `math.all(a == b)`. `int2` неявно превращается в `float2` и `double2`, обратно — только явно с отбрасыванием дробной части: `(int2)v`. Вместо `Vector2Int.FloorToInt(v)`, `RoundToInt`, `CeilToInt` пишите `(int2)math.floor(v)`, `(int2)math.round(v)`, `(int2)math.ceil(v)`. Для целых векторов есть `math.abs`, `math.min`, `math.max`, `math.clamp`, `math.dot`, `math.csum`, `math.cmin`, `math.cmax`, `math.sign`, `math.select`, битовые функции; `Vector2Int.Distance(a, b)` — `math.distance(a, b)` (векторы приводятся к `float2`). Констант направлений нет: `new int2(0, 1)` вместо `Vector2Int.up`, `int2.zero` есть.
example: Клетка сетки под объектом
```csharp
using ZEngine;

public class GridCursor : MonoBehaviour
{
    public float cellSize = 1f;
    public int2 gridSize = new int2(16, 9);

    void Update()
    {
        // Мировая позиция -> клетка: floor, затем явное приведение к int2.
        float2 world = transform.position.xy;
        int2 cell = (int2)math.floor(world / cellSize);
        cell = math.clamp(cell, int2.zero, gridSize - 1);

        // Соседи и манхэттенское расстояние до начала координат.
        int2 right = cell + new int2(1, 0), up = cell + new int2(0, 1);
        int manhattan = math.csum(math.abs(cell));

        // Центр клетки обратно в мир: int2 неявно превращается в float2.
        float2 center = ((float2)cell + 0.5f) * cellSize;
        Debug.Log($"клетка {cell}, справа {right}, сверху {up}, |x|+|y| = {manhattan}, центр {center}");
    }
}
```
members:
# public int2(int x, int y)
# public int2(int v)
# public int2(float2 v)
.ctor: Создаёт вектор: `int2(x, y)`, копию, одно число во все компоненты, а также из `uint`/`uint2`, `bool`/`bool2` и `float`/`float2`, `double`/`double2` (дробная часть отбрасывается к нулю).
# public int x
x: X-компонента.
# public int y
y: Y-компонента.
# public static readonly int2 zero
zero: Вектор `(0, 0)` (статическое поле только для чтения).
# public int this[int index] { get; set; }
this[]: Компонента по индексу: `0` — `x`, `1` — `y`; другой индекс вызывает `ArgumentException`.
# public static implicit operator int2(int v)
operator Implicit: Неявное преобразование числа `int` в вектор (во все компоненты). Обратное направление `int2` → `float2`/`double2` тоже неявное, оно объявлено в этих типах.
# public static explicit operator int2(float2 v)
operator Explicit: Явные преобразования в `int2`: из `float`/`float2` и `double`/`double2` (дробная часть отбрасывается к нулю), из `uint`/`uint2` и `bool`/`bool2`.
# public static int2 operator *(int2 lhs, int2 rhs)
operator Multiply: Покомпонентное произведение; один из операндов может быть числом.
# public static int2 operator +(int2 lhs, int2 rhs)
operator Addition: Покомпонентная сумма; число прибавляется к каждой компоненте.
# public static int2 operator -(int2 lhs, int2 rhs)
operator Subtraction: Покомпонентная разность.
# public static int2 operator /(int2 lhs, int2 rhs)
operator Division: Покомпонентное целочисленное деление (дробная часть отбрасывается к нулю: `-3 / 2 == -1`); для округления вниз у отрицательных используйте `(int2)math.floor((float2)a / b)`.
# public static int2 operator %(int2 lhs, int2 rhs)
operator Modulus: Покомпонентный остаток от деления (знак делимого, как у `int`).
# public static int2 operator ++(int2 val)
operator Increment: Прибавляет `1` к каждой компоненте.
# public static int2 operator --(int2 val)
operator Decrement: Вычитает `1` из каждой компоненты.
# public static bool2 operator <(int2 lhs, int2 rhs)
operator LessThan: Покомпонентное сравнение `<`, результат — `bool2`.
# public static bool2 operator <=(int2 lhs, int2 rhs)
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool2`.
# public static bool2 operator >(int2 lhs, int2 rhs)
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool2`.
# public static bool2 operator >=(int2 lhs, int2 rhs)
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool2`.
# public static int2 operator -(int2 val)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static int2 operator +(int2 val)
operator UnaryPlus: Возвращает вектор без изменений.
# public static int2 operator <<(int2 x, int n)
operator LeftShift: Сдвиг каждой компоненты влево на `n` бит.
# public static int2 operator >>(int2 x, int n)
operator RightShift: Арифметический сдвиг каждой компоненты вправо на `n` бит (знак сохраняется).
# public static bool2 operator ==(int2 lhs, int2 rhs)
operator Equality: Покомпонентное сравнение, результат — `bool2`; в условии — `math.all(a == b)`.
# public static bool2 operator !=(int2 lhs, int2 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool2`; в условии — `math.any(a != b)`.
# public static int2 operator ~(int2 val)
operator OnesComplement: Побитовое отрицание каждой компоненты.
# public static int2 operator &(int2 lhs, int2 rhs)
operator BitwiseAnd: Покомпонентное побитовое И.
# public static int2 operator |(int2 lhs, int2 rhs)
operator BitwiseOr: Покомпонентное побитовое ИЛИ.
# public static int2 operator ^(int2 lhs, int2 rhs)
operator ExclusiveOr: Покомпонентное побитовое исключающее ИЛИ.
# public readonly bool Equals(int2 rhs)
Equals: Сравнение всех компонент с результатом `bool`; подходит для словарей (`Dictionary<int2, T>` — клетки сетки).
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
# public readonly string ToString(string format, IFormatProvider formatProvider)
ToString: Строка вида `int2(1, 2)`; вторая перегрузка форматирует компоненты заданным форматом и провайдером.

@@ ZEngine.int3
# struct int3
summary: Трёхмерный вектор с компонентами `int`: клетки `Tilemap` (`SetTile`, `WorldToCell`, `cellBounds`), позиция и размер `BoundsInt`, индексы вокселей. Замена `Vector3Int` из Unity.
remarks: Устроен как `int2`: покомпонентные `+ - * / %` (целочисленное деление к нулю), побитовые операторы и сдвиги, сравнения с результатом `bool3` (в условии `math.all(a == b)`). `int3` неявно превращается в `float3`, обратно — явно с отбрасыванием дробной части (`(int3)v`); `Vector3Int.FloorToInt(v)` — `(int3)math.floor(v)`, `RoundToInt` — `(int3)math.round(v)`. Констант направлений нет: `new int3(0, 1, 0)` вместо `Vector3Int.up`, `int3.zero` есть. Функции целых векторов — в `math` (`abs`, `min`, `max`, `clamp`, `csum`, `cmax`, `dot`…), `Equals` и `GetHashCode` позволяют использовать `int3` как ключ словаря.
example: Комната из тайлов
```csharp
using ZEngine;
using ZEngine.Tilemaps;

public class RoomBuilder : MonoBehaviour
{
    public Tilemap map;
    public TileBase floor, wall;
    public int3 size = new int3(10, 6, 1);

    void Start()
    {
        var room = new BoundsInt(int3.zero, size);
        foreach (int3 p in room.allPositionsWithin)
        {
            // Край комнаты: x или y на границе (сравнения дают bool3).
            bool3 edge = (p == room.min) | (p == room.max - 1);
            map.SetTile(p, math.any(edge.xy) ? wall : floor);
        }

        // Клетка под объектом: мировая позиция -> int3.
        int3 cell = map.WorldToCell(transform.position);
        Debug.Log($"клетка {cell}, внутри комнаты: {room.Contains(cell)}");
    }
}
```
members:
# public int3(int x, int y, int z)
# public int3(int2 xy, int z)
# public int3(float3 v)
.ctor: Создаёт вектор: `int3(x, y, z)`, из частей `int3(int2 xy, z)` и `int3(x, int2 yz)`, копию, одно число во все компоненты, а также из `uint`/`uint3`, `bool`/`bool3` и `float`/`float3`, `double`/`double3` (дробная часть отбрасывается к нулю).
# public int x
x: X-компонента.
# public int y
y: Y-компонента.
# public int z
z: Z-компонента.
# public static readonly int3 zero
zero: Вектор `(0, 0, 0)` (статическое поле только для чтения).
# public int this[int index] { get; set; }
this[]: Компонента по индексу `0..2` (`x`, `y`, `z`); другой индекс вызывает `ArgumentException`.
# public static implicit operator int3(int v)
operator Implicit: Неявное преобразование числа `int` в вектор (во все компоненты). `int3` → `float3`/`double3` тоже неявное, оно объявлено в этих типах.
# public static explicit operator int3(float3 v)
operator Explicit: Явные преобразования в `int3`: из `float`/`float3` и `double`/`double3` (дробная часть отбрасывается к нулю), из `uint`/`uint3` и `bool`/`bool3`.
# public static int3 operator *(int3 lhs, int3 rhs)
operator Multiply: Покомпонентное произведение; один из операндов может быть числом.
# public static int3 operator +(int3 lhs, int3 rhs)
operator Addition: Покомпонентная сумма; число прибавляется к каждой компоненте.
# public static int3 operator -(int3 lhs, int3 rhs)
operator Subtraction: Покомпонентная разность.
# public static int3 operator /(int3 lhs, int3 rhs)
operator Division: Покомпонентное целочисленное деление (дробная часть отбрасывается к нулю).
# public static int3 operator %(int3 lhs, int3 rhs)
operator Modulus: Покомпонентный остаток от деления (знак делимого).
# public static int3 operator ++(int3 val)
operator Increment: Прибавляет `1` к каждой компоненте.
# public static int3 operator --(int3 val)
operator Decrement: Вычитает `1` из каждой компоненты.
# public static bool3 operator <(int3 lhs, int3 rhs)
operator LessThan: Покомпонентное сравнение `<`, результат — `bool3`.
# public static bool3 operator <=(int3 lhs, int3 rhs)
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool3`.
# public static bool3 operator >(int3 lhs, int3 rhs)
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool3`.
# public static bool3 operator >=(int3 lhs, int3 rhs)
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool3`.
# public static int3 operator -(int3 val)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static int3 operator +(int3 val)
operator UnaryPlus: Возвращает вектор без изменений.
# public static int3 operator <<(int3 x, int n)
operator LeftShift: Сдвиг каждой компоненты влево на `n` бит.
# public static int3 operator >>(int3 x, int n)
operator RightShift: Арифметический сдвиг каждой компоненты вправо на `n` бит.
# public static bool3 operator ==(int3 lhs, int3 rhs)
operator Equality: Покомпонентное сравнение, результат — `bool3`; в условии — `math.all(a == b)`.
# public static bool3 operator !=(int3 lhs, int3 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool3`; в условии — `math.any(a != b)`.
# public static int3 operator ~(int3 val)
operator OnesComplement: Побитовое отрицание каждой компоненты.
# public static int3 operator &(int3 lhs, int3 rhs)
operator BitwiseAnd: Покомпонентное побитовое И.
# public static int3 operator |(int3 lhs, int3 rhs)
operator BitwiseOr: Покомпонентное побитовое ИЛИ.
# public static int3 operator ^(int3 lhs, int3 rhs)
operator ExclusiveOr: Покомпонентное побитовое исключающее ИЛИ.
# public readonly bool Equals(int3 rhs)
Equals: Сравнение всех компонент с результатом `bool`; подходит для словарей.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
# public readonly string ToString(string format, IFormatProvider formatProvider)
ToString: Строка вида `int3(1, 2, 3)`; вторая перегрузка форматирует компоненты заданным форматом и провайдером.

@@ ZEngine.bool3
# struct bool3
summary: Вектор из трёх `bool` — результат покомпонентных сравнений `float3` и `int3` (`a < b`, `a == b`) и маска для `math.select`. Так же устроены `bool2` и `bool4`.
remarks: К одному `bool` вектор сводят `math.all(m)` (все компоненты истинны) и `math.any(m)` (хотя бы одна). Операторы `!`, `&`, `|`, `^` работают покомпонентно и вычисляют обе части (`&&` и `||` к векторам не применяются). `math.select(falseValue, trueValue, mask)` выбирает для каждой компоненты значение по маске, `math.bitmask` упаковывает `bool4` в биты. `==` и `!=` тоже возвращают `bool3`, а `Equals` — один `bool`.
example: Удержание объекта в пределах арены
```csharp
using ZEngine;

public class ArenaClamp : MonoBehaviour
{
    public float3 min = new float3(-10f, 0f, -10f), max = new float3(10f, 5f, 10f);

    void LateUpdate()
    {
        float3 p = transform.position;
        bool3 outside = (p < min) | (p > max);            // покомпонентно
        if (math.any(outside))
        {
            // Вышедшие за край компоненты заменяются зажатыми, остальные не меняются.
            transform.position = math.select(p, math.clamp(p, min, max), outside);
            Debug.Log($"вышли за арену по осям x={outside.x} y={outside.y} z={outside.z}");
        }
    }
}
```
members:
# public bool3(bool x, bool y, bool z)
# public bool3(bool v)
.ctor: Создаёт вектор: `bool3(x, y, z)`, из частей (`bool3(bool2 xy, z)`, `bool3(x, bool2 yz)`), копию или одно значение во все компоненты.
# public bool x
x: X-компонента.
# public bool y
y: Y-компонента.
# public bool z
z: Z-компонента.
# public bool this[int index] { get; set; }
this[]: Компонента по индексу `0..2`; другой индекс вызывает `ArgumentException`.
# public static implicit operator bool3(bool v)
operator Implicit: Неявное преобразование `bool` в вектор с этим значением во всех компонентах.
# public static bool3 operator ==(bool3 lhs, bool3 rhs)
operator Equality: Покомпонентное сравнение, результат — `bool3`.
# public static bool3 operator !=(bool3 lhs, bool3 rhs)
operator Inequality: Покомпонентное `!=`, результат — `bool3`.
# public static bool3 operator !(bool3 val)
operator LogicalNot: Покомпонентное отрицание.
# public static bool3 operator &(bool3 lhs, bool3 rhs)
operator BitwiseAnd: Покомпонентное И (вычисляются оба операнда); второй операнд может быть `bool`.
# public static bool3 operator |(bool3 lhs, bool3 rhs)
operator BitwiseOr: Покомпонентное ИЛИ; второй операнд может быть `bool`.
# public static bool3 operator ^(bool3 lhs, bool3 rhs)
operator ExclusiveOr: Покомпонентное исключающее ИЛИ.
# public readonly bool Equals(bool3 rhs)
Equals: Сравнение всех компонент с результатом `bool`.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(v)`).
# public override readonly string ToString()
ToString: Строка вида `bool3(True, False, True)`.

@@ ZEngine.quaternion
# struct quaternion
summary: Кватернион единичной длины — поворот в 3D. Компоненты лежат в поле `value` (`float4`: `xyz` — ось, умноженная на `sin(угол/2)`, `w` — `cos(угол/2)`). Так хранятся `Transform.rotation`, `Rigidbody.rotation`, `Pose.rotation`. Замена `Quaternion` из Unity, совпадает с `quaternion` из Unity.Mathematics.
remarks: Все углы — в радианах (API `Transform` — `eulerAngles`, `Rotate` — остаётся в градусах). Построение: `quaternion.Euler(x, y, z)` поворачивает сначала вокруг Z, затем X, затем Y — как `Quaternion.Euler` в Unity, поэтому `Quaternion.Euler(30, 45, 0)` переводится в `quaternion.Euler(math.radians(new float3(30f, 45f, 0f)))`; `AxisAngle(axis, angle)` — аналог `AngleAxis` с обратным порядком аргументов и единичной осью; `RotateX/Y/Z` — поворот вокруг одной оси; `LookRotation(forward, up)` требует единичных непараллельных векторов, для произвольного направления (`target - position`) берите `LookRotationSafe`; `FromToRotation` — кратчайший поворот одного направления в другое. Операторов `*` и `==` у кватерниона нет: композиция `q1 * q2` — `math.mul(q1, q2)` (правый поворот применяется первым), поворот вектора `q * v` — `math.mul(q, v)`, обратный поворот — `math.inverse(q)` (для единичного достаточно `math.conjugate`), `Slerp`/`Lerp` — `math.slerp`/`math.nlerp` (`t` не зажимается, при необходимости `math.saturate`), `RotateTowards` — `math.rotatetowards` (шаг в радианах), `Angle` — `math.angle` (радианы), `q.eulerAngles` — `math.Euler(q)` (радианы, `−π..π`), оси повёрнутого объекта — `math.forward(q)`, `math.up(q)`, `math.right(q)`. Сравнение поворотов — `math.angle(a, b) < eps` или `math.abs(math.dot(a, b)) > 1 - eps`: `q` и `-q` задают один поворот, а `Equals` сравнивает компоненты точно. `default(quaternion)` — нулевой кватернион, а не поворот: начальное значение — `quaternion.identity`.
example: Поворот к цели и композиция поворотов
```csharp
using ZEngine;

public class TurnToTarget : MonoBehaviour
{
    public Transform target;
    public float degreesPerSecond = 180f;

    void Update()
    {
        // Куда смотреть: LookRotationSafe принимает направление любой длины.
        float3 dir = target.position - transform.position;
        quaternion want = quaternion.LookRotationSafe(dir, math.up());

        // Равномерный поворот с ограничением угловой скорости (радианы за кадр).
        transform.rotation = math.rotatetowards(transform.rotation, want, math.radians(degreesPerSecond) * Time.deltaTime);

        // Плавное смешивание: t не зажимается, поэтому saturate.
        // transform.rotation = math.slerp(transform.rotation, want, math.saturate(5f * Time.deltaTime));
    }

    void Spin()
    {
        // Как у матриц: правый множитель применяется первым.
        quaternion yaw = quaternion.AxisAngle(math.up(), math.radians(30f));
        quaternion pitch = quaternion.RotateX(math.radians(15f));
        transform.rotation = math.mul(yaw, pitch);

        float3 forward = math.mul(transform.rotation, math.forward());    // поворот вектора
        float3 euler = math.degrees(math.Euler(transform.rotation));       // (15, 30, 0)
        Debug.Log($"{forward} {euler}");
    }
}
```
members:
# public quaternion(float x, float y, float z, float w)
# public quaternion(float4 value)
# public quaternion(float3x3 m)
# public quaternion(float4x4 m)
.ctor: Создаёт кватернион из четырёх компонент или `float4` (без нормализации), либо из матрицы поворота `float3x3` или верхней части 3×3 матрицы `float4x4` (матрица должна быть ортонормированной, без масштаба; результат нормализуется).
# public float4 value
value: Компоненты кватерниона: `value.xyz` — векторная часть, `value.w` — скалярная. Менять их напрямую нужно редко; для построения поворотов служат статические методы.
# public static readonly quaternion identity
identity: Поворот «без поворота» `(0, 0, 0, 1)`; используйте его как начальное значение вместо `default`.
# public static implicit operator quaternion(float4 v)
operator Implicit: Неявное преобразование `float4` в кватернион с теми же компонентами (без нормализации).
# public static quaternion AxisAngle(float3 axis, float angle)
AxisAngle: Поворот на `angle` радиан вокруг оси `axis`; ось должна быть единичной (`math.normalizesafe`). Аналог `Quaternion.AngleAxis(degrees, axis)` с обратным порядком аргументов.
# public static quaternion EulerXYZ(float3 xyz)
# public static quaternion EulerXYZ(float x, float y, float z)
EulerXYZ: Поворот по углам Эйлера в радианах: сначала вокруг X, затем Y, затем Z. Обратная функция — `math.EulerXYZ(q)`.
EulerXZY: Поворот по углам Эйлера в радианах: сначала вокруг X, затем Z, затем Y.
EulerYXZ: Поворот по углам Эйлера в радианах: сначала вокруг Y, затем X, затем Z.
EulerYZX: Поворот по углам Эйлера в радианах: сначала вокруг Y, затем Z, затем X.
EulerZXY: Поворот по углам Эйлера в радианах: сначала вокруг Z, затем X, затем Y — порядок Unity и `Transform.eulerAngles`.
EulerZYX: Поворот по углам Эйлера в радианах: сначала вокруг Z, затем Y, затем X.
# public static quaternion Euler(float3 xyz, RotationOrder order = RotationOrder.ZXY)
# public static quaternion Euler(float x, float y, float z, RotationOrder order = RotationOrder.Default)
Euler: Поворот по углам Эйлера в радианах в порядке `order`; по умолчанию `ZXY`, как у `Quaternion.Euler` в Unity. Градусы переводите `math.radians`.
# public static quaternion RotateX(float angle)
RotateX: Поворот на `angle` радиан вокруг оси X.
# public static quaternion RotateY(float angle)
RotateY: Поворот на `angle` радиан вокруг оси Y.
# public static quaternion RotateZ(float angle)
RotateZ: Поворот на `angle` радиан вокруг оси Z.
# public static quaternion LookRotation(float3 forward, float3 up)
LookRotation: Поворот, при котором локальная ось +Z смотрит вдоль `forward`, а +Y — в сторону `up`. Оба вектора должны быть единичными и непараллельными, иначе результат некорректен (NaN); для произвольных векторов — `LookRotationSafe`.
# public static quaternion LookRotationSafe(float3 forward, float3 up)
LookRotationSafe: То же, что `LookRotation`, но принимает векторы любой длины и возвращает `identity` для нулевого `forward` или `forward`, параллельного `up`. Прямая замена `Quaternion.LookRotation(dir, up)`.
# public static quaternion FromToRotation(float3 from, float3 to)
FromToRotation: Кратчайший поворот, переводящий направление `from` в направление `to` (длины не важны); `identity`, если направления совпадают или одно из них нулевое, поворот на 180° для противоположных.
# public readonly bool Equals(quaternion x)
Equals: Точное сравнение четырёх компонент; повороты `q` и `-q` считаются разными. Для сравнения поворотов используйте `math.angle` или `math.dot`.
# public override readonly int GetHashCode()
GetHashCode: Хэш-код по компонентам (`math.hash(q)`).
# public override readonly string ToString()
# public readonly string ToString(string? format, IFormatProvider? formatProvider)
ToString: Строка вида `quaternion(0f, 0f, 0f, 1f)`; вторая перегрузка форматирует компоненты заданным форматом и провайдером.

@@ ZEngine.RotationOrder
# enum RotationOrder : byte
summary: Порядок элементарных поворотов для углов Эйлера в `quaternion.Euler`, `float3x3.Euler`, `float4x4.Euler`, `RigidTransform.Euler` и `math.Euler(q)`: имя перечисляет оси в порядке применения.
remarks: По умолчанию используется `ZXY` (`Default`): сначала поворот вокруг Z, затем X, затем Y — так устроены `Transform.eulerAngles` и `Quaternion.Euler` в Unity.
members:
# XYZ = 0
XYZ: Сначала вокруг X, затем Y, затем Z.
# XZY = 1
XZY: Сначала вокруг X, затем Z, затем Y.
# YXZ = 2
YXZ: Сначала вокруг Y, затем X, затем Z.
# YZX = 3
YZX: Сначала вокруг Y, затем Z, затем X.
# ZXY = 4
ZXY: Сначала вокруг Z, затем X, затем Y — порядок движка и Unity.
# ZYX = 5
ZYX: Сначала вокруг Z, затем Y, затем X.
# Default = 4
Default: Порядок по умолчанию, то же, что `ZXY`.

@@ ZEngine.float3x3
# struct float3x3
summary: Матрица 3×3 с элементами `float`, хранится столбцами `c0`, `c1`, `c2`: поворот и масштаб без переноса, базис из трёх осей (у матрицы поворота `c0` — правая ось, `c1` — верх, `c2` — вперёд). Так же устроены остальные матрицы `float2x2`…`float4x3`.
remarks: Векторы — столбцы: `v' = math.mul(m, v)`, композиция — `math.mul(a, b)` (сначала `b`). Оператор `*` и остальные арифметические операторы покомпонентные, `==` возвращает `bool3x3`. Конструктор из девяти чисел принимает их по строкам (`m00, m01, m02, m10, …`), хотя хранятся столбцы; индексатор `m[i]` возвращает столбец по ссылке. `new float3x3(q)` — матрица поворота кватерниона, обратно — `new quaternion(m)` (только для ортонормированной матрицы); `new float3x3(m4)` — верхняя левая часть `float4x4`. Обратная, транспонированная и определитель — `math.inverse`, `math.transpose`, `math.determinant`; у матрицы чистого поворота обратная равна транспонированной. Статические построители (`Euler*`, `RotateX/Y/Z`, `AxisAngle`, `LookRotation`) принимают радианы.
example: Базис объекта и произведение матриц
```csharp
using ZEngine;

public class BasisDemo : MonoBehaviour
{
    void Start()
    {
        // Столбцы матрицы поворота — оси объекта в мировых координатах.
        var r = new float3x3(transform.rotation);
        Debug.Log($"right={r.c0} up={r.c1} forward={r.c2}");

        // Масштаб, затем поворот на 90° вокруг Y: произведение — math.mul, оператор * покомпонентный.
        float3x3 m = math.mul(float3x3.RotateY(math.radians(90f)), float3x3.Scale(2f));
        float3 v = math.mul(m, math.right());                 // (0, 0, -2)
        float3 back = math.mul(math.inverse(m), v);           // снова (1, 0, 0)
        Debug.Log($"{v} {back} det={math.determinant(m)}");   // det = 8
    }
}
```
members:
# public float3x3(float3 c0, float3 c1, float3 c2)
# public float3x3(float m00, float m01, float m02, float m10, float m11, float m12, float m20, float m21, float m22)
# public float3x3(quaternion q)
# public float3x3(float4x4 f4x4)
.ctor: Создаёт матрицу: из трёх столбцов, из девяти чисел по строкам, одно число во все элементы, из матрицы поворота кватерниона `q`, из верхней левой части `float4x4`, а также преобразованием `int3x3`, `uint3x3`, `double3x3`, `bool3x3`.
# public float3 c0
c0: Первый столбец (у матрицы поворота — правая ось +X).
# public float3 c1
c1: Второй столбец (верх +Y).
# public float3 c2
c2: Третий столбец (вперёд +Z).
# public static readonly float3x3 identity
identity: Единичная матрица.
# public static readonly float3x3 zero
zero: Нулевая матрица.
# public ref float3 this[int index] { get; }
this[]: Столбец по индексу `0..2` по ссылке (`m[2].y = 1f` меняет элемент строки 1 столбца 2); другой индекс вызывает `ArgumentException`.
# public static implicit operator float3x3(float v)
operator Implicit: Неявные преобразования в `float3x3`: из числа (во все элементы), из `int3x3` и `uint3x3`.
# public static explicit operator float3x3(double3x3 v)
operator Explicit: Явные преобразования в `float3x3`: из `double`/`double3x3` и `bool`/`bool3x3`.
# public static float3x3 operator *(float3x3 lhs, float3x3 rhs)
operator Multiply: Покомпонентное произведение элементов (не матричное!) или умножение всех элементов на число; матричное произведение — `math.mul(a, b)`.
operator Addition: Покомпонентная сумма; число прибавляется к каждому элементу.
operator Subtraction: Покомпонентная разность.
operator Division: Покомпонентное деление (на матрицу или на число).
operator Modulus: Покомпонентный остаток от деления.
operator Increment: Прибавляет `1` к каждому элементу.
operator Decrement: Вычитает `1` из каждого элемента.
operator LessThan: Покомпонентное сравнение `<`, результат — `bool3x3`.
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool3x3`.
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool3x3`.
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool3x3`.
operator UnaryNegation: Матрица с обратным знаком элементов.
operator UnaryPlus: Возвращает матрицу без изменений.
operator Equality: Точное поэлементное сравнение, результат — `bool3x3`.
operator Inequality: Поэлементное `!=`, результат — `bool3x3`.
Equals: Точное сравнение всех элементов с результатом `bool`.
GetHashCode: Хэш-код по элементам (`math.hash(m)`).
ToString: Строка вида `float3x3(1f, 0f, 0f,  0f, 1f, 0f,  0f, 0f, 1f)` — элементы по строкам; вторая перегрузка принимает формат и провайдер.
# public static float3x3 AxisAngle(float3 axis, float angle)
AxisAngle: Матрица поворота на `angle` радиан вокруг единичной оси `axis`.
EulerXYZ: Поворот по углам Эйлера в радианах: сначала X, затем Y, затем Z.
EulerXZY: Поворот по углам Эйлера в радианах: сначала X, затем Z, затем Y.
EulerYXZ: Поворот по углам Эйлера в радианах: сначала Y, затем X, затем Z.
EulerYZX: Поворот по углам Эйлера в радианах: сначала Y, затем Z, затем X.
EulerZXY: Поворот по углам Эйлера в радианах: сначала Z, затем X, затем Y (порядок Unity).
EulerZYX: Поворот по углам Эйлера в радианах: сначала Z, затем Y, затем X.
Euler: Поворот по углам Эйлера в радианах в порядке `order` (по умолчанию `ZXY`).
RotateX: Поворот на `angle` радиан вокруг оси X.
RotateY: Поворот на `angle` радиан вокруг оси Y.
RotateZ: Поворот на `angle` радиан вокруг оси Z.
# public static float3x3 Scale(float s)
# public static float3x3 Scale(float3 v)
Scale: Матрица масштаба: одинакового (`Scale(s)`) или по осям (`Scale(x, y, z)`, `Scale(v)`).
LookRotation: Поворот, у которого +Z смотрит вдоль единичного `forward`, а +Y — в сторону `up` (векторы единичные, непараллельные): столбцы — правая ось, верх и `forward`.
LookRotationSafe: То же, что `LookRotation`, для векторов любой длины; `identity` при вырожденных данных.

@@ ZEngine.float4x4
# struct float4x4
summary: Матрица 4×4 с элементами `float`, хранится столбцами `c0`…`c3`: аффинные преобразования (перенос, поворот, масштаб) и проекции камеры — `Transform.localToWorldMatrix`, `Camera.projectionMatrix`, `Gizmos.matrix`, `Handles.matrix`. Замена `Matrix4x4` из Unity.
remarks: Векторы — столбцы, как в Unity: `p' = math.mul(m, p)`, перенос лежит в `c3.xyz`, оси (с масштабом) — в `c0.xyz`, `c1.xyz`, `c2.xyz`; элемент Unity `m03` — это `m.c3.x`, вообще `m[строка, столбец]` — `m[столбец][строка]`. **Оператор `*` покомпонентный**: произведение матриц — `math.mul(a, b)` (сначала применяется `b`, как у `a * b` в Unity), `==` возвращает `bool4x4`. Конструктор из 16 чисел принимает их по строкам. Перевод с `Matrix4x4`: `TRS`, `Translate`, `Scale` — одноимённые статические методы (`TRS` тоже `T * R * S`), `Matrix4x4.Rotate(q)` — `new float4x4(q, float3.zero)`, `MultiplyPoint3x4(p)` — `math.transform(m, p)`, `MultiplyVector(v)` — `math.rotate(m, v)`, `MultiplyPoint(p)` — `math.transformpoint(m, p)` (с делением на `w`), `MultiplyPoints3x4` — `math.transform(m, source, destination)` на `Span`, `inverse` — `math.inverse(m)` (для поворота с переносом без масштаба быстрее `math.fastinverse`), `transpose` и `determinant` — `math.transpose`, `math.determinant`, `lossyScale` — `math.lossyscale(m)`, `GetPosition()` — `m.c3.xyz`, `rotation` — `new quaternion(m)` (без масштаба), `isIdentity` — `m.Equals(float4x4.identity)` (`math.all` для логических матриц нет). Проекции следуют соглашениям OpenGL (камера смотрит вдоль −Z, глубина клипа −1..1): `Perspective(fovDeg, …)` — `PerspectiveFov(math.radians(fov), …)`, `Ortho(left, right, bottom, top, …)` — `OrthoOffCenter`, `Frustum` — `PerspectiveOffCenter`. `LookAt(eye, target, up)` строит матрицу объекта (объект в `eye`, +Z на цель), а не видовую; видовая матрица камеры — `Camera.worldToCameraMatrix`. Обратная вырожденной матрицы не проверяется и содержит бесконечности и NaN.
example: Матрица TRS и преобразование точек
```csharp
using ZEngine;

public class MatrixDemo : MonoBehaviour
{
    void Start()
    {
        // Перенос * поворот * масштаб; угол — в радианах.
        float4x4 m = float4x4.TRS(new float3(1f, 2f, 3f), quaternion.RotateY(math.radians(90f)), new float3(2f));

        float3 p = math.transform(m, math.forward());       // точка: учитывается перенос, (3, 2, 3)
        float3 d = math.rotate(m, math.forward());          // направление: без переноса, (2, 0, 0)
        float3 back = math.transform(math.inverse(m), p);   // обратно в исходное пространство
        Debug.Log($"{p} {d} {back}  позиция={m.c3.xyz} масштаб={math.lossyscale(m)}");

        // Пакетное преобразование массива точек; буферы могут совпадать.
        var points = new float3[] { float3.zero, new float3(1f), math.up() };
        math.transform(m, points, points);

        // Композиция — math.mul: правая матрица применяется первой.
        float4x4 combined = math.mul(float4x4.Translate(math.up()), float4x4.RotateZ(math.radians(45f)));
        float4x4 inLocal = math.mul(transform.worldToLocalMatrix, combined);
        Debug.Log(inLocal);
    }
}
```
members:
# public float4x4(float4 c0, float4 c1, float4 c2, float4 c3)
# public float4x4(float m00, float m01, float m02, float m03, float m10, ..., float m33)
# public float4x4(float3x3 rotation, float3 translation)
# public float4x4(quaternion rotation, float3 translation)
# public float4x4(RigidTransform transform)
.ctor: Создаёт матрицу: из четырёх столбцов, из 16 чисел по строкам, одно число во все элементы, из поворота (`float3x3` или `quaternion`) и переноса, из `RigidTransform`, а также преобразованием `int4x4`, `uint4x4`, `double4x4`, `bool4x4`.
# public float4 c0
c0: Первый столбец; у матрицы TRS `c0.xyz` — ось X объекта, умноженная на масштаб.
# public float4 c1
c1: Второй столбец; `c1.xyz` — ось Y с масштабом.
# public float4 c2
c2: Третий столбец; `c2.xyz` — ось Z с масштабом.
# public float4 c3
c3: Четвёртый столбец; `c3.xyz` — перенос (позиция), у аффинной матрицы `c3.w = 1`.
# public static readonly float4x4 identity
identity: Единичная матрица.
# public static readonly float4x4 zero
zero: Нулевая матрица.
# public ref float4 this[int index] { get; }
this[]: Столбец по индексу `0..3` по ссылке; элемент строки `r` столбца `c` — `m[c][r]`. Другой индекс вызывает `ArgumentException`.
# public static implicit operator float4x4(float v)
operator Implicit: Неявные преобразования в `float4x4`: из числа (во все элементы), из `int4x4` и `uint4x4`.
# public static explicit operator float4x4(double4x4 v)
operator Explicit: Явные преобразования в `float4x4`: из `double`/`double4x4` и `bool`/`bool4x4`.
# public static float4x4 operator *(float4x4 lhs, float4x4 rhs)
operator Multiply: Покомпонентное произведение элементов или умножение всех элементов на число — **не** матричное произведение `Matrix4x4 * Matrix4x4` из Unity; для композиции преобразований и умножения на вектор используйте `math.mul`.
operator Addition: Покомпонентная сумма; число прибавляется к каждому элементу.
operator Subtraction: Покомпонентная разность.
operator Division: Покомпонентное деление (на матрицу или на число).
operator Modulus: Покомпонентный остаток от деления.
operator Increment: Прибавляет `1` к каждому элементу.
operator Decrement: Вычитает `1` из каждого элемента.
operator LessThan: Покомпонентное сравнение `<`, результат — `bool4x4`.
operator LessThanOrEqual: Покомпонентное сравнение `<=`, результат — `bool4x4`.
operator GreaterThan: Покомпонентное сравнение `>`, результат — `bool4x4`.
operator GreaterThanOrEqual: Покомпонентное сравнение `>=`, результат — `bool4x4`.
operator UnaryNegation: Матрица с обратным знаком элементов.
operator UnaryPlus: Возвращает матрицу без изменений.
operator Equality: Точное поэлементное сравнение, результат — `bool4x4`; «матрицы равны» — `a.Equals(b)` (`math.all` принимает только векторы).
operator Inequality: Поэлементное `!=`, результат — `bool4x4`.
Equals: Точное сравнение всех элементов с результатом `bool`.
GetHashCode: Хэш-код по элементам (`math.hash(m)`).
ToString: Строка вида `float4x4(m00f, m01f, m02f, m03f,  m10f, …)` — элементы по строкам; вторая перегрузка принимает формат и провайдер.
# public static float4x4 AxisAngle(float3 axis, float angle)
AxisAngle: Матрица поворота на `angle` радиан вокруг единичной оси `axis` (без переноса).
EulerXYZ: Поворот по углам Эйлера в радианах: сначала X, затем Y, затем Z.
EulerXZY: Поворот по углам Эйлера в радианах: сначала X, затем Z, затем Y.
EulerYXZ: Поворот по углам Эйлера в радианах: сначала Y, затем X, затем Z.
EulerYZX: Поворот по углам Эйлера в радианах: сначала Y, затем Z, затем X.
EulerZXY: Поворот по углам Эйлера в радианах: сначала Z, затем X, затем Y (порядок Unity).
EulerZYX: Поворот по углам Эйлера в радианах: сначала Z, затем Y, затем X.
Euler: Поворот по углам Эйлера в радианах в порядке `order` (по умолчанию `ZXY`).
RotateX: Поворот на `angle` радиан вокруг оси X.
RotateY: Поворот на `angle` радиан вокруг оси Y.
RotateZ: Поворот на `angle` радиан вокруг оси Z.
# public static float4x4 Scale(float s)
# public static float4x4 Scale(float3 scales)
Scale: Матрица масштаба: одинакового (`Scale(s)`) или по осям (`Scale(x, y, z)`, `Scale(v)`).
# public static float4x4 Translate(float3 vector)
Translate: Матрица переноса на `vector`.
# public static float4x4 LookAt(float3 eye, float3 target, float3 up)
LookAt: Матрица объекта, стоящего в `eye` и смотрящего осью +Z на `target` (верх — в сторону `up`); это преобразование «локальное → мир», а не видовая матрица камеры.
# public static float4x4 LookRotation(float3 forward, float3 up)
LookRotation: Матрица поворота, у которой +Z смотрит вдоль единичного `forward`, а +Y — в сторону `up` (без переноса).
LookRotationSafe: То же, что `LookRotation`, для векторов любой длины; `identity` при вырожденных данных.
# public static float4x4 Ortho(float width, float height, float near, float far)
Ortho: Симметричная ортографическая проекция с шириной `width` и высотой `height` видимой области и плоскостями `near`/`far`. Аналог `Matrix4x4.Ortho(left, right, bottom, top, …)` — `OrthoOffCenter`.
# public static float4x4 OrthoOffCenter(float left, float right, float bottom, float top, float near, float far)
OrthoOffCenter: Ортографическая проекция по границам `left`/`right`/`bottom`/`top` и плоскостям `near`/`far` (как `Matrix4x4.Ortho` в Unity).
# public static float4x4 PerspectiveFov(float verticalFov, float aspect, float near, float far)
PerspectiveFov: Перспективная проекция: `verticalFov` — вертикальный угол обзора в радианах (`Camera.fieldOfView` — в градусах, переводите `math.radians`), `aspect` — ширина/высота, `near`/`far` — плоскости отсечения.
# public static float4x4 PerspectiveOffCenter(float left, float right, float bottom, float top, float near, float far)
PerspectiveOffCenter: Перспективная проекция по границам усечённой пирамиды на ближней плоскости, допускает асимметрию (как `Matrix4x4.Frustum`).
# public static float4x4 TRS(float3 translation, quaternion rotation, float3 scale)
TRS: Матрица «масштаб, затем поворот, затем перенос» (`T * R * S`), как `Matrix4x4.TRS` и `Transform.localToWorldMatrix`.

@@ ZEngine.RigidTransform
# struct RigidTransform
summary: Жёсткое преобразование — поворот `rot` и перенос `pos` без масштаба: компактная замена `float4x4` (7 чисел вместо 16) для поз в вычислениях и заданиях.
remarks: Точка преобразуется как `rot * p + pos`: `math.transform(t, p)`, направление — `math.rotate(t, d)`, композиция — `math.mul(a, b)` (сначала `b`), обратное — `math.inverse(t)`. В матрицу — `new float4x4(t)`, из матрицы без масштаба — `new RigidTransform(m)`. Из `Pose` и `Transform` преобразование собирается конструктором: `new RigidTransform(transform.rotation, transform.position)`. Статические построители (`Euler*`, `RotateX/Y/Z`, `AxisAngle`, `LookRotation`) принимают радианы и дают преобразование без переноса, `Translate` — перенос без поворота.
example: Гнездо на держателе
```csharp
using ZEngine;

public class Socket : MonoBehaviour
{
    public Transform holder;

    // Поза гнезда относительно держателя: 0.5 м вперёд, поворот на 90° вокруг Y.
    RigidTransform local = new RigidTransform(quaternion.RotateY(math.radians(90f)), new float3(0f, 0f, 0.5f));

    void LateUpdate()
    {
        var parent = new RigidTransform(holder.rotation, holder.position);
        RigidTransform world = math.mul(parent, local);       // сначала local, потом parent
        transform.SetPositionAndRotation(world.pos, world.rot);

        // Обратное преобразование: точка мира в системе гнезда.
        float3 p = math.transform(math.inverse(world), Camera.main.transform.position);
        Debug.Log($"камера в системе гнезда: {p}");
    }
}
```
members:
# public RigidTransform(quaternion rotation, float3 translation)
# public RigidTransform(float3x3 rotation, float3 translation)
# public RigidTransform(float4x4 transform)
.ctor: Создаёт преобразование из поворота (`quaternion` или ортонормированной `float3x3`) и переноса, либо из матрицы `float4x4` без масштаба (поворот — из верхней части 3×3, перенос — из `c3.xyz`).
# public quaternion rot
rot: Поворот.
# public float3 pos
pos: Перенос (позиция).
# public static readonly RigidTransform identity
identity: Тождественное преобразование: без поворота и переноса.
# public static RigidTransform AxisAngle(float3 axis, float angle)
AxisAngle: Поворот на `angle` радиан вокруг единичной оси без переноса.
EulerXYZ: Поворот по углам Эйлера в радианах (X, затем Y, затем Z) без переноса.
EulerXZY: Поворот по углам Эйлера в радианах (X, Z, Y) без переноса.
EulerYXZ: Поворот по углам Эйлера в радианах (Y, X, Z) без переноса.
EulerYZX: Поворот по углам Эйлера в радианах (Y, Z, X) без переноса.
EulerZXY: Поворот по углам Эйлера в радианах (Z, X, Y — порядок Unity) без переноса.
EulerZYX: Поворот по углам Эйлера в радианах (Z, Y, X) без переноса.
Euler: Поворот по углам Эйлера в радианах в порядке `order` (по умолчанию `ZXY`) без переноса.
LookRotation: Поворот, при котором +Z смотрит вдоль единичного `forward`, а +Y — в сторону `up`, без переноса.
LookRotationSafe: То же для векторов любой длины; `identity` при вырожденных данных.
RotateX: Поворот на `angle` радиан вокруг X без переноса.
RotateY: Поворот на `angle` радиан вокруг Y без переноса.
RotateZ: Поворот на `angle` радиан вокруг Z без переноса.
# public static RigidTransform Translate(float3 vector)
Translate: Перенос на `vector` без поворота.
Equals: Точное сравнение поворота и переноса.
GetHashCode: Хэш-код (`math.hash(t)`).
ToString: Строка вида `RigidTransform((x, y, z, w),  (x, y, z))`; вторая перегрузка принимает формат и провайдер.

@@ ZEngine.math
# static class math
summary: Математические функции и константы в стиле `Unity.Mathematics.math`: скалярные и покомпонентные функции для всех векторов, геометрия, произведения матриц и кватернионов, битовые операции, хеши, а также помощники из `Mathf` и `Vector3` Unity (`movetowards`, `smoothdamp`, `deltaangle`, `approximately`…). Замена `Mathf`.
remarks: Имена строчные, одно имя покрывает `float`, `double`, `int`, `uint` и все векторы (функция применяется к каждой компоненте): `math.abs(-2f)`, `math.abs(new float3(-1f, 2f, -3f))`. После `using static ZEngine.math;` функции и конструкторы пишутся без префикса: `float3 v = float3(1f, 2f, 3f); float d = dot(v, v);`. Все углы — в радианах (`math.radians`, `math.degrees`; API `Transform` и `Camera.fieldOfView` остаются в градусах). Главные отличия от `Mathf`: `lerp`, `unlerp` и `remap` не зажимают параметр (`Mathf.Lerp(a, b, t)` — `math.lerp(a, b, math.saturate(t))`, `Mathf.InverseLerp` — `math.saturate(math.unlerp(a, b, v))`); `smoothstep(edge0, edge1, x)` возвращает `0..1` (`Mathf.SmoothStep(from, to, t)` — `math.lerp(from, to, math.smoothstep(0f, 1f, t))`); `sign(0)` равен `0`, а не `1`; `Clamp01` — `saturate`; `FloorToInt`/`RoundToInt`/`CeilToInt` — `(int)math.floor(x)`, `(int)math.round(x)`, `(int)math.ceil(x)`; `Deg2Rad`/`Rad2Deg` — `TORADIANS`/`TODEGREES`; `Mathf.Epsilon` (наименьший положительный `float`) — не `math.EPSILON` (машинный эпсилон `1.19e-7`), для порогов лучше задавать свой допуск; `NextPowerOfTwo`/`IsPowerOfTwo` — `ceilpow2`/`ispow2`; `PerlinNoise` — `noise.perlin`. Помощники из Unity, которых нет в Unity.Mathematics (`movetowards`, `smoothdamp`, `deltaangle`, `lerpangle`, `repeat`, `pingpong`, `angle`, `projectonplane`…), сохраняют смысл оригиналов, но принимают радианы, а время кадра передаётся явно: `math.smoothdamp(x, target, ref vel, 0.3f, Time.deltaTime)`. Произведения матриц и кватернионов — `math.mul` (оператор `*` у этих типов покомпонентный). Все функции чистые и работают в заданиях и Burst-коде.
example: Задание, которое двигает точки, и та же математика в главном потоке
```csharp
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Jobs;

[BurstCompile]
struct WaveJob : IJobParallelFor
{
    [ReadOnly] public NativeArray<float3> Rest;      // точки сетки в покое
    public NativeArray<float3> Points;
    public float Seconds;

    public void Execute(int i)
    {
        float3 p = Rest[i];
        // Две волны и шум; аргументы синусов — радианы.
        float wave = math.sin(p.x * 0.8f + Seconds * 2f) * 0.3f + math.cos(p.z * 0.5f + Seconds) * 0.2f;
        float bumps = noise.snoise(new float3(p.xz * 0.25f, Seconds * 0.1f)) * 0.15f;
        p.y = wave + bumps;
        Points[i] = p;
    }
}

public class Water : MonoBehaviour
{
    public int size = 64;
    NativeArray<float3> rest, points;

    void Awake()
    {
        rest = new NativeArray<float3>(size * size, Allocator.Persistent);
        points = new NativeArray<float3>(size * size, Allocator.Persistent);
        for (int i = 0; i < rest.Length; i++)
            rest[i] = new float3(i % size, 0f, i / size);
    }

    void Update()
    {
        new WaveJob { Rest = rest, Points = points, Seconds = Time.time }.Schedule(points.Length, 64).Complete();

        // Высота первой точки -> масштаб буйка: доля в диапазоне, сглаживание, интерполяция.
        float h = points[0].y;
        float t = math.saturate(math.unlerp(-0.65f, 0.65f, h));   // Mathf.InverseLerp
        float s = math.lerp(0.8f, 1.2f, math.smoothstep(0f, 1f, t)); // Mathf.SmoothStep(0.8f, 1.2f, t)
        transform.localScale = new float3(s);
    }

    void OnDestroy()
    {
        rest.Dispose();
        points.Dispose();
    }
}
```
members:
# public const float E = 2.7182817f
E: Число e (2,71828…) типа `float`.
LOG2E: log₂ e (1,4427…).
LOG10E: log₁₀ e (0,4343…).
LN2: ln 2 (0,6931…).
LN10: ln 10 (2,3026…).
# public const float PI = 3.1415927f
PI: Число π (3,14159…) типа `float`.
PI2: 2π — то же, что `TAU`.
PIHALF: π/2 — четверть оборота в радианах.
TAU: 2π — полный оборот в радианах.
# public const float TODEGREES = 57.29578f
TODEGREES: 180/π — множитель перевода радианов в градусы (`Mathf.Rad2Deg`); то же делает `math.degrees(x)`.
# public const float TORADIANS = 0.017453292f
TORADIANS: π/180 — множитель перевода градусов в радианы (`Mathf.Deg2Rad`); то же делает `math.radians(x)`.
SQRT2: √2 (1,4142…).
# public const float EPSILON = 1.1920929E-07f
EPSILON: Машинный эпсилон `float` — разница между `1` и следующим представимым числом (≈1,19e-7). Это не `Mathf.Epsilon` (≈1,4e-45, наименьшее положительное число).
INFINITY: Положительная бесконечность `float` (`Mathf.Infinity`); отрицательная — `-math.INFINITY`.
NAN: «Не число» (`float.NaN`); проверка — `math.isnan(x)`, а не `x == math.NAN`.
FLT_MIN_NORMAL: Наименьшее положительное нормализованное `float` (≈1,18e-38); порог, ниже которого `normalizesafe` возвращает значение по умолчанию.
E_DBL: Число e типа `double`.
LOG2E_DBL: log₂ e типа `double`.
LOG10E_DBL: log₁₀ e типа `double`.
LN2_DBL: ln 2 типа `double`.
LN10_DBL: ln 10 типа `double`.
PI_DBL: Число π типа `double`.
PI2_DBL: 2π типа `double`.
PIHALF_DBL: π/2 типа `double`.
TAU_DBL: 2π типа `double`.
TODEGREES_DBL: 180/π типа `double`.
TORADIANS_DBL: π/180 типа `double`.
SQRT2_DBL: √2 типа `double`.
EPSILON_DBL: Машинный эпсилон `double` (≈2,22e-16).
INFINITY_DBL: Положительная бесконечность `double`.
NAN_DBL: «Не число» типа `double`.
DBL_MIN_NORMAL: Наименьшее положительное нормализованное `double` (≈2,23e-308).
# public static float abs(float x)
# public static float3 abs(float3 x)
abs: Модуль числа или каждой компоненты вектора (`int`, `long`, `float`, `double` и их векторы).
# public static float sin(float x)
sin: Синус угла в радианах; для векторов — покомпонентно.
cos: Косинус угла в радианах; для векторов — покомпонентно.
tan: Тангенс угла в радианах.
asin: Арксинус, результат в радианах `−π/2..π/2` (`NaN` вне `[-1, 1]`).
acos: Арккосинус, результат в радианах `0..π` (`NaN` вне `[-1, 1]`).
atan: Арктангенс, результат в радианах `−π/2..π/2`.
sinh: Гиперболический синус.
cosh: Гиперболический косинус.
tanh: Гиперболический тангенс (`−1..1`).
# public static float atan2(float y, float x)
atan2: Угол в радианах `−π..π` от оси X до точки `(x, y)`; первый аргумент — `y`. Угол направления на плоскости: `math.atan2(dir.y, dir.x)`.
sqrt: Квадратный корень (`NaN` для отрицательных).
rsqrt: Обратный квадратный корень `1 / sqrt(x)`.
rcp: Обратное значение `1 / x`.
exp: Экспонента `eˣ`; есть перегрузка для кватерниона (экспонента кватерниона).
exp2: `2ˣ`.
exp10: `10ˣ`.
log: Натуральный логарифм; есть перегрузка для кватерниона. Логарифм по произвольному основанию — `math.log(x) / math.log(b)`.
log2: Логарифм по основанию 2.
log10: Десятичный логарифм.
# public static float pow(float x, float y)
pow: Возведение `x` в степень `y` (покомпонентно для векторов).
floor: Округление вниз до целого (результат того же вещественного типа); `Mathf.FloorToInt(x)` — `(int)math.floor(x)`.
ceil: Округление вверх до целого; `Mathf.CeilToInt(x)` — `(int)math.ceil(x)`.
round: Округление к ближайшему целому, при равном расстоянии — к чётному (`2.5 → 2`, `3.5 → 4`), как у `Mathf.Round`.
trunc: Отбрасывание дробной части (округление к нулю).
frac: Дробная часть `x − floor(x)`, всегда в `[0, 1)` (для отрицательных `frac(-0.25) = 0.75`).
# public static float fmod(float x, float y)
fmod: Остаток от деления `x % y` со знаком `x` (как оператор `%`); для зацикливания в `[0, length)` — `math.repeat`.
# public static float min(float x, float y)
min: Меньшее из двух значений (покомпонентно для векторов); если `y` — `NaN`, возвращается `x`. Минимум компонент одного вектора — `math.cmin`.
max: Большее из двух значений (покомпонентно); если `y` — `NaN`, возвращается `x`. Максимум компонент — `math.cmax`.
# public static float clamp(float valueToClamp, float lowerBound, float upperBound)
clamp: Ограничивает значение диапазоном `[lowerBound, upperBound]` (порядок аргументов как у `Mathf.Clamp`); для векторов границы покомпонентные.
saturate: Ограничивает значение диапазоном `[0, 1]` (`Mathf.Clamp01`).
# public static float lerp(float start, float end, float t)
# public static float3 lerp(float3 start, float3 end, float t)
lerp: Линейная интерполяция `start + t * (end − start)` **без ограничения** `t`; для поведения `Mathf.Lerp`/`Vector3.Lerp` используйте `math.lerp(a, b, math.saturate(t))`. У векторов `t` может быть числом или вектором той же размерности.
# public static float unlerp(float start, float end, float x)
unlerp: Обратная интерполяция: доля `(x − start) / (end − start)` без ограничения; при `start == end` — деление на ноль (`NaN` или бесконечность). `Mathf.InverseLerp` — `math.saturate(math.unlerp(a, b, v))`.
# public static float remap(float srcStart, float srcEnd, float dstStart, float dstEnd, float x)
remap: Переводит `x` из диапазона `[srcStart, srcEnd]` в `[dstStart, dstEnd]` линейно, без ограничения.
mad: Умножение со сложением `mulA * mulB + addC`.
# public static float smoothstep(float xMin, float xMax, float x)
smoothstep: Плавная ступенька: `0` при `x <= xMin`, `1` при `x >= xMax`, между ними — кривая `3t² − 2t³`. Аргументы — границы и значение, а не `from, to, t`, как у `Mathf.SmoothStep`.
# public static float step(float threshold, float x)
step: `1`, если `x >= threshold`, иначе `0` (порог — первый аргумент).
# public static float sign(float x)
sign: Знак: `1`, `-1` или `0` для нуля (у `Mathf.Sign(0)` было `1`).
square: Квадрат `x * x`.
# public static float radians(float x)
radians: Переводит градусы в радианы (`x * TORADIANS`); удобно для векторов углов: `math.radians(new float3(30f, 45f, 0f))`.
degrees: Переводит радианы в градусы (`x * TODEGREES`).
isnan: `true` для `NaN` (для векторов — `bool`-вектор).
isinf: `true` для бесконечности любого знака.
isfinite: `true` для конечного числа (не `NaN` и не бесконечность).
# public static float select(float falseValue, float trueValue, bool test)
# public static float3 select(float3 falseValue, float3 trueValue, bool3 test)
select: Выбор без ветвления: `trueValue`, если `test` истинно, иначе `falseValue` (первым идёт значение для `false`); с маской `boolN` выбирает покомпонентно.
countbits: Количество единичных бит.
lzcnt: Количество ведущих нулевых бит (32 или 64 для нуля).
tzcnt: Количество младших нулевых бит (32 или 64 для нуля).
reversebits: Биты в обратном порядке.
# public static int rol(int x, int n)
rol: Циклический сдвиг бит влево на `n`.
ror: Циклический сдвиг бит вправо на `n`.
ceilpow2: Наименьшая степень двойки, не меньшая `x` (`Mathf.NextPowerOfTwo`); для `0` возвращает `0`.
ceillog2: `ceil(log₂ x)` для положительного `x`.
floorlog2: `floor(log₂ x)` для положительного `x`.
ispow2: `true`, если `x` — положительная степень двойки (`Mathf.IsPowerOfTwo`).
asint: Биты `float` (или `uint`), прочитанные как `int`, без преобразования значения.
asuint: Биты `float` (или `int`), прочитанные как `uint`.
asfloat: Биты `int`/`uint`, прочитанные как `float`.
f16tof32: Число половинной точности (младшие 16 бит `uint`) в `float`.
f32tof16: `float` в число половинной точности (младшие 16 бит результата), с округлением к ближайшему чётному.
# public static float chgsign(float x, float y)
chgsign: `x` с изменённым знаком там, где `y` отрицательно (`x * sign(y)` без умножения, для `y = 0` знак не меняется).
# public static void sincos(float x, out float s, out float c)
sincos: Синус и косинус угла (радианы) за один вызов.
# public static float modf(float x, out float i)
modf: Разделяет число на целую часть (в `i`, округление к нулю) и дробную (результат, со знаком `x`).
length: Длина вектора (`Vector3.magnitude`); для числа — модуль, для кватерниона — длина четырёх компонент.
lengthsq: Квадрат длины (`sqrMagnitude`) — дешевле `length` и подходит для сравнения расстояний.
# public static float distance(float3 x, float3 y)
distance: Расстояние между точками (`Vector3.Distance`).
distancesq: Квадрат расстояния: `math.distancesq(a, b) < r * r` без корня.
# public static float4x4 mul(float4x4 a, float4x4 b)
# public static float4 mul(float4x4 a, float4 b)
# public static float3 mul(quaternion q, float3 v)
mul: Произведение: матрица × матрица (`mul(a, b)` применяет сначала `b`, как `a * b` у `Matrix4x4`), матрица × вектор-столбец (`mul(m, v)`), вектор-строка × матрица (`mul(v, m)`), кватернион × кватернион (композиция поворотов, сначала правый), кватернион × вектор (поворот, `Quaternion * Vector3`), `RigidTransform` × `RigidTransform` или `float4`. Размеры согласуются: `float3x4 × float4x2 → float3x2`. Оператор `*` у матриц и кватернионов этого не делает.
# public static float determinant(float4x4 m)
determinant: Определитель квадратной матрицы `2×2`, `3×3` или `4×4`.
# public static float4x4 inverse(float4x4 m)
inverse: Обратная квадратная матрица (вырожденная не проверяется: получаются бесконечности и `NaN`), обратный кватернион (сопряжённый, делённый на квадрат длины) или обратное `RigidTransform`.
# public static float4x4 fastinverse(float4x4 m)
fastinverse: Быстрая обратная для матрицы поворота с переносом (ортонормированная часть 3×3 без масштаба, нижняя строка `0 0 0 1`).
any: `true`, если хотя бы одна компонента истинна (у числовых векторов — отлична от нуля): `math.any(a != b)`.
all: `true`, если все компоненты истинны (у числовых векторов — отличны от нуля): `math.all(a == b)`.
# public static uint hash(float3 v)
hash: Быстрый некриптографический хеш (`uint`) вектора, матрицы, кватерниона или `RigidTransform`; на нём построены `GetHashCode`. Подходит для хеш-таблиц и как зерно `Random`.
hashwide: Вектор хешей той же ширины, что значение (`uint3` для `float3`, `uint4` для матриц с 4 строками): удобно, чтобы смешивать несколько хешей без потери качества.
dot: Скалярное произведение векторов (`Vector3.Dot`) или кватернионов.
csum: Сумма компонент вектора.
cmin: Наименьшая компонента вектора.
cmax: Наибольшая компонента вектора.
normalize: Единичный вектор того же направления (или нормализованный кватернион); для нулевого вектора — `NaN`. Если вектор может быть нулевым, используйте `normalizesafe`.
# public static float3 normalizesafe(float3 x, float3 defaultvalue = default)
normalizesafe: Единичный вектор или `defaultvalue` (по умолчанию нулевой вектор; у кватерниона — `identity`), если длина слишком мала — замена `Vector3.normalized`.
# public static float3 reflect(float3 i, float3 n)
reflect: Отражение направления `i` от поверхности с единичной нормалью `n` (`Vector3.Reflect`).
# public static float3 refract(float3 i, float3 n, float indexOfRefraction)
refract: Преломление единичного направления `i` на поверхности с единичной нормалью `n` при отношении показателей `indexOfRefraction`; при полном внутреннем отражении — нулевой вектор.
# public static float3 project(float3 a, float3 ontoB)
project: Проекция `a` на направление `ontoB` (длина `ontoB` не важна); для нулевого `ontoB` — `NaN`.
projectsafe: То же, что `project`, но для нулевого `ontoB` возвращает `defaultValue` (по умолчанию ноль) — замена `Vector3.Project`.
# public static float3 faceforward(float3 n, float3 i, float3 ng)
faceforward: `n`, развёрнутая навстречу `i`: `n`, если `dot(ng, i) < 0`, иначе `-n`.
# public static float3 cross(float3 x, float3 y)
cross: Векторное произведение `float3` или `double3` (`Vector3.Cross`).
# public static float3 float3(float x, float y, float z)
bool2: Функция-конструктор `bool2` с теми же вариантами, что у конструктора; после `using static ZEngine.math;` пишется без `new`: `bool2(true, false)`.
bool3: Функция-конструктор `bool3`.
bool4: Функция-конструктор `bool4`.
int2: Функция-конструктор `int2`: `math.int2(1, 2)`, из числа, из `float2` (с отбрасыванием дробной части) и т. д.
int3: Функция-конструктор `int3`.
int4: Функция-конструктор `int4`.
uint2: Функция-конструктор `uint2`.
uint3: Функция-конструктор `uint3`.
uint4: Функция-конструктор `uint4`.
float2: Функция-конструктор `float2`: `math.float2(1f, 2f)`, из числа, из `int2` и т. д.
float3: Функция-конструктор `float3`: `math.float3(1f, 2f, 3f)`, `float3(xy, z)`, из числа и других векторов.
float4: Функция-конструктор `float4`: `math.float4(v, 1f)` и другие сочетания частей.
double2: Функция-конструктор `double2`.
double3: Функция-конструктор `double3`.
double4: Функция-конструктор `double4`.
half: Функция-конструктор `half` — числа половинной точности из `float` или `double`.
half2: Функция-конструктор `half2`.
half3: Функция-конструктор `half3`.
half4: Функция-конструктор `half4`.
bool2x2: Функция-конструктор `bool2x2`: из 2 столбцов `bool2` или одного значения во все элементы.
bool2x3: Функция-конструктор `bool2x3`: из 3 столбцов `bool2` или одного значения во все элементы.
bool2x4: Функция-конструктор `bool2x4`: из 4 столбцов `bool2` или одного значения во все элементы.
bool3x2: Функция-конструктор `bool3x2`: из 2 столбцов `bool3` или одного значения во все элементы.
bool3x3: Функция-конструктор `bool3x3`: из 3 столбцов `bool3` или одного значения во все элементы.
bool3x4: Функция-конструктор `bool3x4`: из 4 столбцов `bool3` или одного значения во все элементы.
bool4x2: Функция-конструктор `bool4x2`: из 2 столбцов `bool4` или одного значения во все элементы.
bool4x3: Функция-конструктор `bool4x3`: из 3 столбцов `bool4` или одного значения во все элементы.
bool4x4: Функция-конструктор `bool4x4`: из 4 столбцов `bool4` или одного значения во все элементы.
int2x2: Функция-конструктор `int2x2`: из 2 столбцов `int2`, из 4 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×2 другого типа.
int2x3: Функция-конструктор `int2x3`: из 3 столбцов `int2`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×3 другого типа.
int2x4: Функция-конструктор `int2x4`: из 4 столбцов `int2`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×4 другого типа.
int3x2: Функция-конструктор `int3x2`: из 2 столбцов `int3`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×2 другого типа.
int3x3: Функция-конструктор `int3x3`: из 3 столбцов `int3`, из 9 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×3 другого типа.
int3x4: Функция-конструктор `int3x4`: из 4 столбцов `int3`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×4 другого типа.
int4x2: Функция-конструктор `int4x2`: из 2 столбцов `int4`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×2 другого типа.
int4x3: Функция-конструктор `int4x3`: из 3 столбцов `int4`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×3 другого типа.
int4x4: Функция-конструктор `int4x4`: из 4 столбцов `int4`, из 16 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×4 другого типа.
uint2x2: Функция-конструктор `uint2x2`: из 2 столбцов `uint2`, из 4 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×2 другого типа.
uint2x3: Функция-конструктор `uint2x3`: из 3 столбцов `uint2`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×3 другого типа.
uint2x4: Функция-конструктор `uint2x4`: из 4 столбцов `uint2`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×4 другого типа.
uint3x2: Функция-конструктор `uint3x2`: из 2 столбцов `uint3`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×2 другого типа.
uint3x3: Функция-конструктор `uint3x3`: из 3 столбцов `uint3`, из 9 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×3 другого типа.
uint3x4: Функция-конструктор `uint3x4`: из 4 столбцов `uint3`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×4 другого типа.
uint4x2: Функция-конструктор `uint4x2`: из 2 столбцов `uint4`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×2 другого типа.
uint4x3: Функция-конструктор `uint4x3`: из 3 столбцов `uint4`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×3 другого типа.
uint4x4: Функция-конструктор `uint4x4`: из 4 столбцов `uint4`, из 16 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×4 другого типа.
float2x2: Функция-конструктор `float2x2`: из 2 столбцов `float2`, из 4 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×2 другого типа.
float2x3: Функция-конструктор `float2x3`: из 3 столбцов `float2`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×3 другого типа.
float2x4: Функция-конструктор `float2x4`: из 4 столбцов `float2`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×4 другого типа.
float3x2: Функция-конструктор `float3x2`: из 2 столбцов `float3`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×2 другого типа.
float3x3: Функция-конструктор `float3x3`: из 3 столбцов `float3`, из 9 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×3 другого типа, а также из кватерниона (матрица поворота) и из верхней части `float4x4`.
float3x4: Функция-конструктор `float3x4`: из 4 столбцов `float3`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×4 другого типа.
float4x2: Функция-конструктор `float4x2`: из 2 столбцов `float4`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×2 другого типа.
float4x3: Функция-конструктор `float4x3`: из 3 столбцов `float4`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×3 другого типа.
float4x4: Функция-конструктор `float4x4`: из 4 столбцов `float4`, из 16 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×4 другого типа, а также из поворота (`float3x3` или `quaternion`) и переноса и из `RigidTransform`.
double2x2: Функция-конструктор `double2x2`: из 2 столбцов `double2`, из 4 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×2 другого типа.
double2x3: Функция-конструктор `double2x3`: из 3 столбцов `double2`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×3 другого типа.
double2x4: Функция-конструктор `double2x4`: из 4 столбцов `double2`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 2×4 другого типа.
double3x2: Функция-конструктор `double3x2`: из 2 столбцов `double3`, из 6 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×2 другого типа.
double3x3: Функция-конструктор `double3x3`: из 3 столбцов `double3`, из 9 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×3 другого типа.
double3x4: Функция-конструктор `double3x4`: из 4 столбцов `double3`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 3×4 другого типа.
double4x2: Функция-конструктор `double4x2`: из 2 столбцов `double4`, из 8 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×2 другого типа.
double4x3: Функция-конструктор `double4x3`: из 3 столбцов `double4`, из 12 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×3 другого типа.
double4x4: Функция-конструктор `double4x4`: из 4 столбцов `double4`, из 16 элементов по строкам, из числа во все элементы или преобразованием матрицы 4×4 другого типа.
# public static float4x3 transpose(float3x4 v)
transpose: Транспонированная матрица (строки становятся столбцами, `float3x4` → `float4x3`); у матрицы чистого поворота она равна обратной.
# public static float3 up()
# public static float3 up(quaternion q)
up: `(0, 1, 0)` — `Vector3.up`; перегрузка `up(q)` — ось +Y, повёрнутая кватернионом (`math.mul(q, math.up())`).
down: `(0, -1, 0)` — `Vector3.down`.
forward: `(0, 0, 1)` — `Vector3.forward`; перегрузка `forward(q)` — ось +Z, повёрнутая кватернионом (направление взгляда).
back: `(0, 0, -1)` — `Vector3.back`.
left: `(-1, 0, 0)` — `Vector3.left`.
right: `(1, 0, 0)` — `Vector3.right`; перегрузка `right(q)` — ось +X, повёрнутая кватернионом.
# public static int bitmask(bool4 value)
bitmask: Упаковывает `bool4` в биты `0..3` (`x` — младший бит).
aslong: Биты `double` (или `ulong`), прочитанные как `long`.
asulong: Биты `double` (или `long`), прочитанные как `ulong`.
asdouble: Биты `long`/`ulong`, прочитанные как `double`.
# public static void orthonormal_basis(float3 normal, out float3 basis1, out float3 basis2)
orthonormal_basis: Два единичных вектора, образующих с единичной нормалью `normal` ортонормированный базис (касательная и бинормаль без выбора «верха»).
# public static float movetowards(float current, float target, float maxDelta)
# public static float3 movetowards(float3 current, float3 target, float maxDistanceDelta)
movetowards: Сдвигает `current` к `target` не более чем на `maxDelta` (для векторов — по прямой на расстояние), не перелетая цель (`Mathf.MoveTowards`, `Vector3.MoveTowards`); отрицательное значение отдаляет от цели.
# public static float repeat(float t, float length)
repeat: Зацикливает `t` в диапазоне `[0, length)` (`Mathf.Repeat`), в том числе для отрицательных `t`.
pingpong: Значение, качающееся между `0` и `length` по мере роста `t` (`Mathf.PingPong`).
# public static float deltaangle(float current, float target)
deltaangle: Кратчайшая разность углов `target − current` в радианах, `−π..π` (`Mathf.DeltaAngle` работал в градусах).
lerpangle: Интерполяция углов в радианах по кратчайшей дуге; `t` зажимается в `[0, 1]`, как у `Mathf.LerpAngle`.
movetowardsangle: Как `movetowards`, но для углов в радианах — по кратчайшей дуге.
# public static float3 smoothdamp(float3 current, float3 target, ref float3 currentVelocity, float smoothTime, float deltaTime)
# public static float3 smoothdamp(float3 current, float3 target, ref float3 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
smoothdamp: Плавно приближает `current` к `target` критически демпфированной пружиной (`SmoothDamp` Unity): `currentVelocity` хранится между вызовами, `smoothTime` — примерное время сближения в секундах, `maxSpeed` ограничивает скорость; время кадра `deltaTime` передаётся явно (обычно `Time.deltaTime`). Есть для `float` и `float2…float4`.
smoothdampangle: Как `smoothdamp`, но для угла в радианах — по кратчайшей дуге.
# public static bool approximately(float a, float b)
approximately: `true`, если числа равны с относительной погрешностью около `1e-6` (`Mathf.Approximately`).
# public static float angle(float3 from, float3 to)
# public static float angle(quaternion q1, quaternion q2)
angle: Угол в радианах `0..π` между векторами `float2`/`float3` (`0`, если один нулевой; `Vector3.Angle` давал градусы) или между двумя поворотами (`Quaternion.Angle`).
# public static float signedangle(float3 from, float3 to, float3 axis)
signedangle: Угол в радианах от `from` к `to` со знаком: для `float3` — вокруг оси `axis`: плюс, если поворот от `from` к `to` идёт в ту же сторону, что положительный поворот вокруг `axis` (`quaternion.AxisAngle(axis, a)` с `a > 0`, `transform.Rotate`), то есть по знаку `dot(axis, cross(from, to))`; `signedangle(math.forward(), math.right(), math.up())` равен `+π/2`. Для `float2` — плюс против часовой стрелки (от +X к +Y).
# public static float3 slerp(float3 a, float3 b, float t)
# public static quaternion slerp(quaternion q1, quaternion q2, float t)
slerp: Сферическая интерполяция без ограничения `t`: для векторов направление идёт по дуге, длина — линейно (`Vector3.SlerpUnclamped`), для кватернионов — по кратчайшей дуге с постоянной угловой скоростью. Поведение `Quaternion.Slerp` — `math.slerp(a, b, math.saturate(t))`.
# public static float3 rotatetowards(float3 current, float3 target, float maxRadiansDelta, float maxMagnitudeDelta)
# public static quaternion rotatetowards(quaternion from, quaternion to, float maxRadiansDelta)
rotatetowards: Поворачивает вектор к направлению `target` не более чем на `maxRadiansDelta` радиан, меняя длину не более чем на `maxMagnitudeDelta`; для кватерниона — поворот `from` к `to` не более чем на `maxRadiansDelta` (`Quaternion.RotateTowards` принимал градусы).
# public static float3 clamplength(float3 v, float maxLength)
clamplength: Вектор того же направления с длиной не больше `maxLength`; короткий возвращается без изменений (`ClampMagnitude`).
# public static float3 projectonplane(float3 v, float3 normal)
projectonplane: Составляющая `v`, перпендикулярная нормали плоскости `normal` (длина нормали не важна); при нулевой нормали — `v` (`Vector3.ProjectOnPlane`).
# public static void orthonormalize(ref float3 normal, ref float3 tangent)
orthonormalize: Делает векторы единичными и взаимно перпендикулярными (Грам — Шмидт); `normal` сохраняет направление, `tangent` (и `binormal`) ортогонализируются к нему (`Vector3.OrthoNormalize`).
# public static float2 perpendicular(float2 v)
perpendicular: Вектор, повёрнутый на 90° против часовой стрелки: `(-y, x)` (`Vector2.Perpendicular`).
closestpow2: Ближайшая к `value` степень двойки, при равном расстоянии — меньшая (`Mathf.ClosestPowerOfTwo`).
gammatolinear: Значение из гамма-пространства (sRGB) в линейное по точной кривой sRGB (`Mathf.GammaToLinearSpace`).
lineartogamma: Значение из линейного пространства в гамма (sRGB) (`Mathf.LinearToGammaSpace`).
# public static float3 transformpoint(float4x4 m, float3 p)
transformpoint: Точка, преобразованная полной матрицей с делением на `w` (`Matrix4x4.MultiplyPoint`) — для матриц проекции.
# public static float3 lossyscale(float4x4 m)
lossyscale: Масштаб матрицы TRS — длины первых трёх столбцов (приблизителен при скосе).
# public static float3 transform(float4x4 a, float3 b)
# public static float3 transform(RigidTransform a, float3 pos)
# public static void transform(float4x4 m, ReadOnlySpan<float3> source, Span<float3> destination)
transform: Точка, преобразованная аффинной частью матрицы (перенос учитывается, `Matrix4x4.MultiplyPoint3x4`) или `RigidTransform`; перегрузка со `Span` обрабатывает массив точек (`min(source.Length, destination.Length)` штук, буферы могут совпадать).
# public static float3 rotate(float4x4 a, float3 b)
# public static float3 rotate(quaternion q, float3 v)
rotate: Направление, преобразованное без переноса: верхней частью 3×3 матрицы (поворот и масштаб, `Matrix4x4.MultiplyVector`), поворотом `RigidTransform` или кватернионом (то же, что `mul(q, v)`); перегрузка со `Span` — для массива направлений.
# public static quaternion quaternion(float x, float y, float z, float w)
quaternion: Функция-конструктор `quaternion`: из четырёх компонент, `float4`, матрицы поворота `float3x3` или `float4x4`.
# public static quaternion conjugate(quaternion q)
conjugate: Сопряжённый кватернион `(-x, -y, -z, w)`; для единичного кватерниона это обратный поворот, дешевле `inverse`.
unitexp: Экспонента кватерниона с `w = 0` (векторная часть — ось × угол); результат единичный. Вместе с `unitlog` служит для интерполяции и усреднения поворотов.
unitlog: Логарифм единичного кватерниона: векторная часть — ось × половина угла, `w = 0`.
# public static quaternion nlerp(quaternion q1, quaternion q2, float t)
nlerp: Нормализованная линейная интерполяция поворотов по кратчайшей дуге, `t` не зажимается; дешевле `slerp`, угловая скорость немного неравномерна (`Quaternion.LerpUnclamped`).
# public static float3 EulerXYZ(quaternion q)
EulerXYZ: Углы Эйлера в радианах для порядка XYZ: `quaternion.EulerXYZ(math.EulerXYZ(q))` даёт тот же поворот. Вблизи шарнирного замка последний угол равен `0`.
EulerXZY: Углы Эйлера в радианах для порядка XZY (обратная к `quaternion.EulerXZY`).
EulerYXZ: Углы Эйлера в радианах для порядка YXZ (обратная к `quaternion.EulerYXZ`).
EulerYZX: Углы Эйлера в радианах для порядка YZX (обратная к `quaternion.EulerYZX`).
EulerZXY: Углы Эйлера в радианах для порядка ZXY — порядка Unity; `math.degrees(math.EulerZXY(q))` заменяет `q.eulerAngles` (диапазон `−180..180` вместо `0..360`).
EulerZYX: Углы Эйлера в радианах для порядка ZYX (обратная к `quaternion.EulerZYX`).
# public static float3 Euler(quaternion q, RotationOrder order = RotationOrder.Default)
Euler: Углы Эйлера кватерниона в радианах для порядка `order` (по умолчанию `ZXY`, как `eulerAngles` в Unity).
# public static RigidTransform RigidTransform(quaternion rot, float3 pos)
RigidTransform: Функция-конструктор `RigidTransform`: из поворота и переноса, из `float3x3` и переноса или из `float4x4`.

@@ ZEngine.noise
# static class noise
summary: Функции шума для процедурной генерации: классический шум Перлина, симплекс-шум, шум с вращающимися градиентами, клеточный шум (Ворлея) и прежний `Mathf.PerlinNoise`. Совпадает с `Unity.Mathematics.noise`.
remarks: Градиентные шумы возвращают значения примерно в `−1..1`: классический `cnoise` равен `0` в целых точках решётки, `pnoise` повторяется с целым периодом `rep` по каждой оси, симплекс-шум `snoise` дешевле в высоких размерностях и умеет возвращать градиент. `srnoise`/`srdnoise` — двумерный симплекс-шум с поворотом градиентов на `rot` оборотов (анимация «течения» без сдвига картины), `psrnoise`/`psrdnoise` — его бесшовные варианты (`per.x` — целое, `per.y` — чётное целое); варианты с `d` возвращают `float3(значение, d/dx, d/dy)`. `cellular` даёт расстояния до ближайшей (F1, в `x`) и второй (F2, в `y`) точки-ячейки: `F1` — «пятна», `F2 − F1` — «трещины»; `cellular2x2` и `cellular2x2x2` быстрее, но иногда ошибаются в F2. `perlin` — улучшенный шум Перлина в диапазоне `0..1` с периодом 256, тот же, что `Mathf.PerlinNoise`: `Mathf.PerlinNoise(x, y)` — `noise.perlin(new float2(x, y))`, `Mathf.PerlinNoise1D(x)` — `noise.perlin(x)`. Несколько октав складывают вручную (fBm, см. пример). Функции чистые и работают в заданиях и Burst-коде.
example: Мерцание, покачивание, рельеф из октав и трещины
```csharp
using ZEngine;

public class NoiseDemo : MonoBehaviour
{
    public float speed = 1.5f;
    public float scale = 0.1f;

    void Update()
    {
        float t = Time.time * speed;

        // perlin — прежний Mathf.PerlinNoise: значения 0..1.
        float flicker = noise.perlin(new float2(t, 0f));
        transform.localScale = new float3(math.lerp(0.9f, 1.1f, flicker));

        // Симплекс-шум примерно в -1..1; третья координата — время, картина плавно меняется.
        float3 p = transform.position;
        float sway = noise.snoise(new float3(p.xz * scale, t * 0.2f));

        // Несколько октав (fBm): частота растёт вдвое, вклад падает вдвое.
        float height = 0f, amp = 0.5f, freq = scale;
        for (int i = 0; i < 4; i++)
        {
            height += amp * noise.cnoise(p.xz * freq);
            freq *= 2f;
            amp *= 0.5f;
        }

        // Клеточный шум: x — до ближайшей точки (F1), y — до второй (F2); F2 - F1 — «трещины».
        float2 f = noise.cellular(p.xz * scale);
        Debug.Log($"sway={sway:0.00} height={height:0.00} cracks={f.y - f.x:0.00}");
    }
}
```
members:
# public static float cnoise(float2 P)
# public static float cnoise(float3 P)
# public static float cnoise(float4 P)
cnoise: Классический шум Перлина в 2D, 3D или 4D, значения примерно в `−1..1`, `0` в целых точках решётки.
# public static float pnoise(float2 P, float2 rep)
pnoise: Классический шум Перлина, повторяющийся с периодом `rep` (целые числа) по каждой оси — для бесшовных текстур; 2D, 3D и 4D.
# public static float snoise(float2 v)
# public static float snoise(float3 v, out float3 gradient)
snoise: Симплекс-шум в 2D, 3D или 4D, значения примерно в `−1..1`; перегрузка для `float3` с `out gradient` возвращает ещё и аналитический градиент (для нормалей рельефа).
# public static float srnoise(float2 pos, float rot)
srnoise: Двумерный симплекс-шум с градиентами, повёрнутыми на `rot` оборотов (`1` — полный оборот); без `rot` — `0`. Изменение `rot` со временем даёт «текучую» анимацию.
# public static float3 srdnoise(float2 pos, float rot)
srdnoise: То же, что `srnoise`, с производными: `x` — значение, `y` и `z` — частные производные по `x` и `y`.
# public static float psrnoise(float2 pos, float2 per, float rot)
psrnoise: Бесшовный вариант `srnoise` с периодом `per` (`per.x` — положительное целое, `per.y` — положительное чётное целое).
# public static float3 psrdnoise(float2 pos, float2 per, float rot)
psrdnoise: Бесшовный вариант `srdnoise`: значение и частные производные с периодом `per`.
# public static float2 cellular(float2 P)
# public static float2 cellular(float3 P)
cellular: Клеточный шум (Ворлея) в 2D или 3D: `x` — расстояние до ближайшей точки-ячейки (F1), `y` — до второй (F2); поиск в окрестности 3×3 (3×3×3).
# public static float2 cellular2x2(float2 P)
cellular2x2: Быстрый двумерный клеточный шум с поиском 2×2; F2 (и изредка F1) может быть неточным.
# public static float2 cellular2x2x2(float3 P)
cellular2x2x2: Быстрый трёхмерный клеточный шум с поиском 2×2×2; F2 (и изредка F1) может быть неточным.
# public static float perlin(float2 p)
# public static float perlin(float x)
perlin: Улучшенный шум Перлина (2002) в диапазоне `0..1` с периодом 256 по каждой оси — прежний `Mathf.PerlinNoise(x, y)`; одномерная перегрузка равна `perlin(new float2(x, 0.5f))` (`Mathf.PerlinNoise1D`).

@@ ZEngine.Color
# struct Color
summary: Цвет RGBA с компонентами `float` (обычно `0..1`; значения вне диапазона допустимы для HDR и не зажимаются).
remarks: Для перевода между гамма- и линейным пространством служат свойства `linear` и `gamma`. `==` сравнивает компоненты строго, без допуска, и, в отличие от векторов `math`, возвращает `bool`. Операторы `+ - * /` работают покомпонентно, включая альфу, без зажима. `Color.Lerp` зажимает `t`, как в Unity. Для 8-битного представления используйте `Color32` (неявные преобразования в обе стороны), для четырёхмерного вектора — неявное преобразование в `float4` и обратно: так к цветам применимы функции `math` (`Color c = math.lerp((float4)a, b, t)`).
example: Цвет по HSV и плавное затухание
```csharp
using ZEngine;

public class ColorCycle : MonoBehaviour
{
    public float speed = 0.2f;
    MeshRenderer rend;

    void Start() => rend = GetComponent<MeshRenderer>();

    void Update()
    {
        // Оттенок бежит по кругу, насыщенность и яркость фиксированы.
        float hue = math.repeat(Time.time * speed, 1f);
        Color c = Color.HSVToRGB(hue, 0.8f, 1f);

        // Полупрозрачная смесь с белым.
        c = Color.Lerp(c, Color.white, 0.3f);
        c.a = 0.75f;
        rend.color = c;

        Color.RGBToHSV(c, out float h, out float s, out float v);
        Debug.Log($"h={h:0.00} s={s:0.00} v={v:0.00}  серый={c.grayscale:0.00}");
    }
}
```
members:
# public Color(float r, float g, float b, float a = 1f)
.ctor: Создаёт цвет из компонент `r`, `g`, `b` и `a` (по умолчанию `1`, непрозрачный).
# public float r
r: Красная компонента.
# public float g
g: Зелёная компонента.
# public float b
b: Синяя компонента.
# public float a
a: Альфа (непрозрачность): `0` — прозрачный, `1` — непрозрачный.
# public static Color white { get; }
white: Белый `(1, 1, 1, 1)`.
# public static Color black { get; }
black: Чёрный `(0, 0, 0, 1)`.
# public static Color red { get; }
red: Красный `(1, 0, 0, 1)`.
# public static Color green { get; }
green: Зелёный `(0, 1, 0, 1)`.
# public static Color blue { get; }
blue: Синий `(0, 0, 1, 1)`.
# public static Color yellow { get; }
yellow: Жёлтый `(1, 0.92, 0.016, 1)`.
# public static Color cyan { get; }
cyan: Голубой `(0, 1, 1, 1)`.
# public static Color magenta { get; }
magenta: Пурпурный `(1, 0, 1, 1)`.
# public static Color gray { get; }
gray: Серый `(0.5, 0.5, 0.5, 1)`.
# public static Color grey { get; }
grey: Синоним `gray`.
# public static Color clear { get; }
clear: Полностью прозрачный чёрный `(0, 0, 0, 0)`.
# public float this[int i] { get; set; }
this[]: Доступ к компоненте по индексу `0..3` (`r`, `g`, `b`, `a`); другой индекс вызывает `IndexOutOfRangeException`.
# public float grayscale { get; }
grayscale: Яркость цвета в градациях серого: `0.299 r + 0.587 g + 0.114 b`.
# public float maxColorComponent { get; }
maxColorComponent: Наибольшая из компонент `r`, `g`, `b` (альфа не учитывается).
# public Color gamma { get; }
gamma: Цвет, переведённый из линейного пространства в гамма (sRGB); альфа не меняется.
# public Color linear { get; }
linear: Цвет, переведённый из гамма-пространства (sRGB) в линейное; альфа не меняется.
# public static Color Lerp(Color a, Color b, float t)
Lerp: Линейная интерполяция всех четырёх компонент (включая альфу); `t` зажимается в `[0, 1]`.
# public static Color LerpUnclamped(Color a, Color b, float t)
LerpUnclamped: Линейная интерполяция компонент без ограничения `t`.
# public static Color HSVToRGB(float h, float s, float v, bool hdr = true)
HSVToRGB: Цвет из оттенка `h`, насыщенности `s` и яркости `v` (каждая `0..1`; дробная часть `h` задаёт круг оттенков); при `hdr = false` результат зажимается в `0..1`; альфа равна `1`.
# public static void RGBToHSV(Color rgb, out float h, out float s, out float v)
RGBToHSV: Раскладывает цвет на оттенок `h`, насыщенность `s` и яркость `v` (каждая `0..1`); альфа игнорируется.
# public static Color operator +(Color a, Color b)
operator Addition: Покомпонентная сумма цветов, включая альфу, без зажима.
# public static Color operator -(Color a, Color b)
operator Subtraction: Покомпонентная разность цветов, включая альфу, без зажима.
# public static Color operator *(Color a, float s)
# public static Color operator *(float s, Color a)
# public static Color operator *(Color a, Color b)
operator Multiply: Умножение: `Color * float` и `float * Color` — все компоненты (включая альфу) на число, `Color * Color` — покомпонентно.
# public static Color operator /(Color a, float s)
operator Division: Деление всех компонент (включая альфу) на число.
# public static bool operator ==(Color a, Color b)
operator Equality: Строгое сравнение всех четырёх компонент.
# public static bool operator !=(Color a, Color b)
operator Inequality: `true`, если хотя бы одна компонента отличается.
# public static implicit operator float4(Color c)
# public static implicit operator Color(float4 v)
operator Implicit: Неявные преобразования `Color` ↔ `float4` (`r,g,b,a` ↔ `x,y,z,w`).
# public bool Equals(Color o)
# public override bool Equals(object? obj)
Equals: Строгое сравнение с другим `Color` (или объектом) по четырём компонентам.
# public override int GetHashCode()
GetHashCode: Хэш-код по четырём компонентам.
# public override string ToString()
ToString: Строка вида `RGBA(r, g, b, a)` с тремя знаками после запятой и инвариантной культурой.

@@ ZEngine.Color32
# struct Color32
summary: Цвет RGBA в 8-битном представлении (каждая компонента `byte`, `0..255`): компактное хранение, пиксели текстур.
remarks: Неявно преобразуется в `Color` и обратно: из `Color` компоненты умножаются на 255, округляются и зажимаются в `0..255`, в `Color` делятся на 255.
members:
# public Color32(byte r, byte g, byte b, byte a)
.ctor: Создаёт цвет из четырёх компонент `r`, `g`, `b`, `a` в диапазоне `0..255`.
# public byte r
r: Красная компонента (`0..255`).
# public byte g
g: Зелёная компонента (`0..255`).
# public byte b
b: Синяя компонента (`0..255`).
# public byte a
a: Альфа (`0..255`): `0` — прозрачный, `255` — непрозрачный.
# public static implicit operator Color32(Color c)
# public static implicit operator Color(Color32 c)
operator Implicit: Неявные преобразования `Color` ↔ `Color32` (`0..1` ↔ `0..255`, с округлением и зажимом).
# public bool Equals(Color32 o)
# public override bool Equals(object? obj)
Equals: Сравнение с другим `Color32` (или объектом) по всем четырём компонентам.
# public override int GetHashCode()
GetHashCode: Хэш-код по четырём компонентам.
# public override string ToString()
ToString: Строка вида `RGBA(r, g, b, a)` с целыми значениями.

@@ ZEngine.Rect
# struct Rect
summary: Прямоугольник с осями, параллельными координатным: позиция (`x`, `y`) и размер (`width`, `height`); используется в Editor GUI и UI.
remarks: `x`/`y` — минимальный угол прямоугольника, `xMax = x + width`. `Contains` считает максимальные границы исключёнными, `Overlaps` не считает касание пересечением. Сеттеры `xMin`/`yMin`/`min` двигают только минимальную границу (меняя `width`/`height` так, чтобы максимум остался на месте), а `position` и `center` сдвигают прямоугольник целиком.
example: Проверка попадания и нормализованные координаты
```csharp
using ZEngine;

public class RectDemo : MonoBehaviour
{
    void Start()
    {
        var area = new Rect(10f, 20f, 200f, 100f);        // x, y, ширина, высота
        var other = Rect.MinMaxRect(150f, 50f, 300f, 90f);

        Debug.Log(area.Contains(new float2(50f, 50f)));   // True
        Debug.Log(area.Overlaps(other));                  // True
        Debug.Log(area.center);                           // float2(110f, 70f)

        // Точка в центре прямоугольника и обратное преобразование.
        float2 p = Rect.NormalizedToPoint(area, new float2(0.5f, 0.5f));
        float2 n = Rect.PointToNormalized(area, p);
        Debug.Log($"{p} -> {n}");
    }
}
```
members:
# public Rect(float x, float y, float width, float height)
# public Rect(float2 position, float2 size)
# public Rect(Rect source)
.ctor: Создаёт прямоугольник: из `x`, `y`, `width`, `height`, из позиции и размера (`float2`) или копированием другого `Rect`.
# public float x
x: X-координата минимального угла.
# public float y
y: Y-координата минимального угла.
# public float width
width: Ширина.
# public float height
height: Высота.
# public static Rect zero { get; }
zero: Прямоугольник `(0, 0, 0, 0)`.
# public float2 position { get; set; }
position: Позиция (`x`, `y`); при записи прямоугольник сдвигается целиком.
# public float2 size { get; set; }
size: Размер (`width`, `height`).
# public float2 center { get; set; }
center: Центр прямоугольника; при записи прямоугольник сдвигается с сохранением размера.
# public float2 min { get; set; }
min: Минимальный угол `(xMin, yMin)`; при записи максимальный угол остаётся на месте.
# public float2 max { get; set; }
max: Максимальный угол `(xMax, yMax)`; при записи изменяются `width` и `height`, позиция остаётся.
# public float xMin { get; set; }
xMin: Минимальная граница по X (`x`); при записи максимальная граница остаётся на месте (меняется `width`).
# public float yMin { get; set; }
yMin: Минимальная граница по Y (`y`); при записи максимальная граница остаётся на месте (меняется `height`).
# public float xMax { get; set; }
xMax: Максимальная граница по X (`x + width`); при записи изменяется `width`.
# public float yMax { get; set; }
yMax: Максимальная граница по Y (`y + height`); при записи изменяется `height`.
# public static Rect MinMaxRect(float xmin, float ymin, float xmax, float ymax)
MinMaxRect: Создаёт прямоугольник по минимальному и максимальному углам.
# public void Set(float x, float y, float width, float height)
Set: Задаёт `x`, `y`, `width` и `height` за один вызов.
# public bool Contains(float2 point)
# public bool Contains(float3 point)
Contains: `true`, если точка лежит внутри прямоугольника (минимальные границы включены, максимальные — нет); для `float3` `z` игнорируется.
# public bool Overlaps(Rect other)
Overlaps: `true`, если прямоугольники пересекаются (простое касание границ не считается).
# public static float2 NormalizedToPoint(Rect rectangle, float2 normalizedRectCoordinates)
NormalizedToPoint: Точка внутри `rectangle` по нормализованным координатам (`(0, 0)` — минимальный угол, `(1, 1)` — максимальный); координаты зажимаются в `[0, 1]`.
# public static float2 PointToNormalized(Rect rectangle, float2 point)
PointToNormalized: Нормализованные координаты точки внутри `rectangle` (обратно `NormalizedToPoint`), зажатые в `[0, 1]`.
# public static bool operator ==(Rect a, Rect b)
operator Equality: Строгое сравнение `x`, `y`, `width` и `height`.
# public static bool operator !=(Rect a, Rect b)
operator Inequality: `true`, если хотя бы одно поле отличается.
# public bool Equals(Rect o)
# public override bool Equals(object? obj)
Equals: Строгое сравнение с другим `Rect` (или объектом) по всем полям.
# public override int GetHashCode()
GetHashCode: Хэш-код по `x`, `y`, `width`, `height`.
# public override string ToString()
ToString: Строка вида `(x:.., y:.., width:.., height:..)` с двумя знаками после запятой.

@@ ZEngine.Bounds
# struct Bounds
summary: Ограничивающий объём, выровненный по осям (AABB): центр и размер; границы коллайдеров и рендереров.
remarks: Внутри хранятся центр и `extents` (половина размера); `size = extents * 2`. Операторы `==`/`!=` сравнивают с допуском, как в Unity (квадрат расстояния между центрами и между `extents` меньше `1e-10`), и возвращают `bool`; `Equals` сравнивает строго. `Intersects` и `Contains` считают границу включённой.
example: Объединение границ и проверка луча
```csharp
using ZEngine;

public class BoundsDemo : MonoBehaviour
{
    void Start()
    {
        var box = new Bounds(float3.zero, new float3(2f));          // центр, полный размер
        box.Encapsulate(new float3(5f, 0f, 0f));                    // расширить до точки
        Debug.Log($"min={box.min} max={box.max} size={box.size}");

        var ray = new Ray(new float3(-10f, 0f, 0f), math.right());
        if (box.IntersectRay(ray, out float dist))
            Debug.Log($"луч входит на расстоянии {dist}");

        float3 nearest = box.ClosestPoint(new float3(0f, 10f, 0f));
        Debug.Log($"ближайшая точка {nearest}, расстояние^2 = {box.SqrDistance(new float3(0f, 10f, 0f))}");
    }
}
```
members:
# public Bounds(float3 center, float3 size)
.ctor: Создаёт объём по центру `center` и полному размеру `size`.
# public float3 center { get; set; }
center: Центр объёма.
# public float3 size { get; set; }
size: Полный размер по осям (`extents * 2`); при записи центр не меняется.
# public float3 extents { get; set; }
extents: Половина размера по осям; при записи центр не меняется.
# public float3 min { get; set; }
min: Минимальный угол `center - extents`; при записи максимальный угол остаётся на месте.
# public float3 max { get; set; }
max: Максимальный угол `center + extents`; при записи минимальный угол остаётся на месте.
# public void SetMinMax(float3 min, float3 max)
SetMinMax: Задаёт объём по минимальному и максимальному углам.
# public void Encapsulate(float3 point)
# public void Encapsulate(Bounds bounds)
Encapsulate: Расширяет объём так, чтобы он включал точку или другой `Bounds`.
# public void Expand(float amount)
# public void Expand(float3 amount)
Expand: Увеличивает `size` на `amount` по каждой оси (на одно число или `float3`); границы сдвигаются симметрично на `amount / 2`.
# public bool Intersects(Bounds bounds)
Intersects: `true`, если объёмы пересекаются (касание граней считается пересечением).
# public bool Contains(float3 point)
Contains: `true`, если точка внутри объёма или на его границе.
# public float SqrDistance(float3 point)
SqrDistance: Квадрат расстояния от точки до объёма (`0` для точки внутри).
# public float3 ClosestPoint(float3 point)
ClosestPoint: Ближайшая к точке точка объёма (сама точка, если она внутри).
# public bool IntersectRay(Ray ray, out float distance)
# public bool IntersectRay(Ray ray)
IntersectRay: `true`, если луч (вперёд от начала) пересекает объём; в `distance` — расстояние вдоль луча до первого касания (`0`, если начало луча внутри). Перегрузка без `out` только проверяет пересечение.
# public static bool operator ==(Bounds a, Bounds b)
operator Equality: Приблизительное равенство центров и `extents` (через `float3 ==`).
# public static bool operator !=(Bounds a, Bounds b)
operator Inequality: Отрицание `==`.
# public bool Equals(Bounds o)
# public override bool Equals(object? obj)
Equals: Строгое сравнение центра и `extents` (или объекта).
# public override int GetHashCode()
GetHashCode: Хэш-код по центру и `extents`.
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `Center: (..), Extents: (..)`; по умолчанию формат `0.##`, можно передать формат и провайдер.

@@ ZEngine.BoundsInt
# struct BoundsInt
summary: Целочисленный прямоугольный объём (позиция минимального угла и размер в клетках): диапазоны ячеек `Tilemap`, например `cellBounds`.
remarks: Максимум (`xMax`, `max`) исключается из объёма: допустимы ячейки `xMin <= x < xMax`. В отличие от `Bounds`, поля `x`/`y`/`z`, `min` и `max` доступны только для чтения — меняйте `position` и `size`.
members:
# public BoundsInt(int3 position, int3 size)
# public BoundsInt(int x, int y, int z, int sx, int sy, int sz)
.ctor: Создаёт объём по позиции минимального угла и размеру или по шести целым: `x, y, z, sx, sy, sz`.
# public int3 position
position: Минимальный угол объёма (включительно).
# public int3 size
size: Размер объёма по осям в клетках.
# public int x { get; }
x: X-координата минимального угла (то же, что `position.x`).
# public int y { get; }
y: Y-координата минимального угла (то же, что `position.y`).
# public int z { get; }
z: Z-координата минимального угла (то же, что `position.z`).
# public int xMin { get; }
xMin: Минимальная X (включительно).
# public int yMin { get; }
yMin: Минимальная Y (включительно).
# public int zMin { get; }
zMin: Минимальная Z (включительно).
# public int xMax { get; }
xMax: Максимальная X, не входящая в объём: `position.x + size.x`.
# public int yMax { get; }
yMax: Максимальная Y, не входящая в объём: `position.y + size.y`.
# public int zMax { get; }
zMax: Максимальная Z, не входящая в объём: `position.z + size.z`.
# public int3 min { get; }
min: Минимальный угол (то же, что `position`).
# public int3 max { get; }
max: Максимальный угол, не входящий в объём: `position + size`.
# public IEnumerable<int3> allPositionsWithin { get; }
allPositionsWithin: Перечисляет все ячейки внутри объёма: `z` — внешний цикл, `x` меняется быстрее всего.
# public bool Contains(int3 p)
Contains: `true`, если ячейка `p` лежит внутри объёма (минимум включён, максимум — нет).
# public override string ToString()
ToString: Строка вида `Position: (x, y, z), Size: (x, y, z)`.

@@ ZEngine.Plane
# struct Plane
summary: Бесконечная плоскость, заданная нормалью и расстоянием: проверка стороны, проекция точки, пересечение с лучом.
remarks: Уравнение плоскости `dot(normal, p) + distance = 0`; `distance` — это минус смещение плоскости от начала координат вдоль нормали. Нормаль нормализуется конструкторами и методами `Set*`, но не при прямой записи в `normal`.
example: Точка под курсором на плоскости земли
```csharp
using ZEngine;

public class GroundPicker : MonoBehaviour
{
    void Update()
    {
        var ground = new Plane(math.up(), float3.zero);            // нормаль и точка плоскости
        Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
        if (ground.Raycast(ray, out float t))
        {
            float3 hit = ray.GetPoint(t);                          // точка на плоскости
            Debug.Log($"{hit}, над землёй: {ground.GetSide(transform.position)}");
        }
    }
}
```
members:
# public Plane(float3 inNormal, float3 inPoint)
# public Plane(float3 inNormal, float d)
# public Plane(float3 a, float3 b, float3 c)
.ctor: Создаёт плоскость: по нормали и точке плоскости, по нормали и расстоянию `d` (поле `distance`) или по трём точкам; нормаль нормализуется.
# public float3 normal { get; set; }
normal: Единичная нормаль плоскости.
# public float distance { get; set; }
distance: Расстояние в уравнении плоскости `dot(normal, p) + distance = 0` (минус смещение вдоль нормали от начала координат).
# public Plane flipped { get; }
flipped: Копия плоскости с обратной нормалью (та же плоскость, другая «лицевая» сторона).
# public void SetNormalAndPosition(float3 inNormal, float3 inPoint)
SetNormalAndPosition: Задаёт плоскость по нормали и точке на плоскости (нормаль нормализуется).
# public void Set3Points(float3 a, float3 b, float3 c)
Set3Points: Задаёт плоскость по трём точкам; нормаль — нормализованное `(b − a) × (c − a)`.
# public void Flip()
Flip: Меняет направление нормали на обратное на месте.
# public void Translate(float3 translation)
# public static Plane Translate(Plane plane, float3 translation)
Translate: Сдвигает плоскость на вектор: метод экземпляра изменяет плоскость, статический возвращает новую.
# public float3 ClosestPointOnPlane(float3 point)
ClosestPointOnPlane: Ближайшая к `point` точка на плоскости (проекция).
# public float GetDistanceToPoint(float3 point)
GetDistanceToPoint: Расстояние от `point` до плоскости со знаком: положительное со стороны нормали.
# public bool GetSide(float3 point)
GetSide: `true`, если точка лежит с той стороны, куда направлена нормаль (строго).
# public bool SameSide(float3 inPt0, float3 inPt1)
SameSide: `true`, если обе точки лежат по одну сторону плоскости.
# public bool Raycast(Ray ray, out float enter)
Raycast: Пересечение луча с плоскостью: `true` и расстояние вдоль луча в `enter`, если плоскость впереди; `false`, если луч параллелен плоскости или она позади (начало луча на плоскости тоже даёт `false`).
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(normal:(..), distance:..)`; по умолчанию формат `0.##`, можно передать формат и провайдер.

@@ ZEngine.Ray
# struct Ray
summary: Луч: начало `origin` и направление `direction`; используется в запросах `Physics`, `Camera.ScreenPointToRay`, `Plane.Raycast`, `Bounds.IntersectRay`.
remarks: Конструктор нормализует направление, но при прямой записи в поле `direction` нормализация не выполняется — точка `GetPoint(d)` тогда будет на расстоянии `d * |direction|`.
members:
# public Ray(float3 origin, float3 direction)
.ctor: Создаёт луч с началом `origin`; `direction` нормализуется.
# public float3 origin
origin: Начало луча в мировых координатах.
# public float3 direction
direction: Направление луча (единичный вектор, если задан через конструктор).
# public float3 GetPoint(float distance)
GetPoint: Точка на луче на расстоянии `distance` от начала: `origin + direction * distance`.

@@ ZEngine.Pose
# struct Pose
summary: Поза в пространстве — позиция и поворот без масштаба.
remarks: Для вычислений с позами (композиция, обратная поза, преобразование точек) удобнее `RigidTransform` с функциями `math.mul`, `math.inverse`, `math.transform`: `new RigidTransform(pose.rotation, pose.position)`.
members:
# public Pose(float3 position, quaternion rotation)
.ctor: Создаёт позу из позиции и поворота.
# public float3 position
position: Позиция.
# public quaternion rotation
rotation: Поворот.
# public static Pose identity { get; }
identity: Поза в начале координат без поворота.
# public float3 forward { get; }
forward: Направление «вперёд» позы: `math.mul(rotation, math.forward())`.
# public float3 right { get; }
right: Направление «вправо» позы: `math.mul(rotation, math.right())`.
# public float3 up { get; }
up: Направление «вверх» позы: `math.mul(rotation, math.up())`.
# public Pose GetTransformedBy(Pose lhs)
GetTransformedBy: Выражает позу в системе координат `lhs`: позиция `lhs.position + math.mul(lhs.rotation, position)`, поворот `math.mul(lhs.rotation, rotation)`.
# public override string ToString()
ToString: Строка вида `(position, rotation)`.

@@ ZEngine.LayerMask
# struct LayerMask
summary: Битовая маска слоёв (бит `i` — слой `i`) для запросов физики и камер.
remarks: Неявно преобразуется в `int` и из `int`, поэтому передаётся в `Physics.Raycast` и подобные методы. Имена слоёв задаются в Project Settings → Layers; поиск по имени чувствителен к регистру.
example: Маска слоёв для луча
```csharp
using ZEngine;

public class Shooter : MonoBehaviour
{
    public LayerMask hitMask;           // удобно настраивать в Inspector

    void Update()
    {
        // Маска из имён слоёв (неизвестные имена игнорируются).
        int enemies = LayerMask.GetMask("Default", "Enemy");

        // Один слой по индексу и инверсия: всё, кроме слоя объекта.
        int notMe = ~(1 << gameObject.layer);

        if (Physics.Raycast(transform.position, transform.forward, out RaycastHit hit, 50f, enemies & notMe))
            Debug.Log($"{LayerMask.LayerToName(hit.gameObject.layer)}: {hit.gameObject.name}");
    }
}
```
members:
# public int value { get; set; }
value: Битовая маска слоёв.
# public static implicit operator int(LayerMask mask)
# public static implicit operator LayerMask(int intVal)
operator Implicit: Неявные преобразования `LayerMask` ↔ `int` без изменения значения.
# public static int NameToLayer(string layerName)
NameToLayer: Индекс слоя (`0..31`) по имени из Project Settings; `-1`, если слоя с таким именем нет или имя пустое.
# public static string LayerToName(int layer)
LayerToName: Имя слоя по индексу `0..31`; пустая строка, если индекс вне диапазона.
# public static int GetMask(params string[] layerNames)
GetMask: Маска, объединяющая перечисленные слои по именам; неизвестные имена пропускаются.
# public bool Equals(LayerMask o)
# public override bool Equals(object? obj)
Equals: Сравнение масок (с другим `LayerMask` или объектом).
# public override int GetHashCode()
GetHashCode: Хэш-код — значение маски.
# public override string ToString()
ToString: Значение маски в виде десятичного числа.

@@ ZEngine.Random
# struct Random
summary: Генератор псевдослучайных чисел — один тип для двух стилей: статические члены повторяют `UnityEngine.Random` (общий генератор главного потока: `Random.value`, `Random.Range`, точки на сфере, повороты, цвета), а экземпляр — генератор `Unity.Mathematics.Random` для заданий и Burst-кода (`NextFloat3`, `NextInt`…).
remarks: Статические члены берут числа из одного общего генератора; `Random.InitState(seed)` делает последовательность воспроизводимой. `Random.Range(float, float)` возвращает значение от `min` до `max` (максимум практически не достигается), в `Range(int, int)` максимум исключён, при `min > max` для целых генерируется исключение. Экземпляр — генератор xorshift32 из одного поля `state`: он ничего не выделяет, копируется как значение и годится для заданий (статические члены в Burst-коде запрещены). Создавайте его с ненулевым зерном: `new Random(seed)`, а для элемента параллельного задания — `Random.CreateFromIndex((uint)index)`, чтобы у соседних индексов были несвязанные последовательности. **`new Random()` без аргумента даёт незасеянный генератор** (C# не вызывает конструктор с необязательным параметром) — первый `Next*` бросит `InvalidOperationException`. Генератор — значение: передавайте его по `ref` или сохраняйте обратно в поле, иначе копия будет повторять одни и те же числа. Одинаковое зерно даёт одинаковую последовательность на всех платформах. При `using System;` имя `Random` неоднозначно (`System.Random`): добавьте `using Random = ZEngine.Random;`.
example: Случайное размещение и генератор в задании
```csharp
using ZEngine;
using ZEngine.Collections;
using ZEngine.Jobs;

struct ScatterJob : IJobParallelFor
{
    public NativeArray<float3> Positions;
    public uint Seed;

    public void Execute(int i)
    {
        // Свой генератор на каждый индекс: результат не зависит от порядка потоков.
        var rng = Random.CreateFromIndex(Seed + (uint)i);
        float2 p = rng.NextFloat2Direction() * rng.NextFloat(0f, 20f);
        Positions[i] = new float3(p.x, 0f, p.y);
    }
}

public class Scatter : MonoBehaviour
{
    public GameObject prefab;
    public int count = 10;

    void Start()
    {
        Random.InitState(42);                                // воспроизводимая раскладка
        for (int i = 0; i < count; i++)
        {
            float2 p = Random.insideUnitCircle * 5f;         // точка в круге радиуса 5
            var rot = quaternion.RotateY(math.radians(Random.Range(0f, 360f)));
            var go = Instantiate(prefab, new float3(p.x, 0f, p.y), rot);
            var r = go.GetComponent<MeshRenderer>();
            if (r != null) r.color = Random.ColorHSV(0f, 1f, 0.6f, 1f, 0.8f, 1f);
        }

        // Экземпляр: состояние живёт в переменной, каждый Next* его продвигает.
        var rng = new Random(12345u);
        int dice = rng.NextInt(1, 7);                        // 1..6
        float3 jitter = rng.NextFloat3(-0.1f, 0.1f);

        var positions = new NativeArray<float3>(1000, Allocator.TempJob);
        new ScatterJob { Positions = positions, Seed = 7u }.Schedule(positions.Length, 64).Complete();
        Debug.Log($"{dice} {jitter} {positions[0]}");
        positions.Dispose();
    }
}
```
members:
# public static float value { get; }
value: Случайное число от `0` до `1` из общего генератора (единица практически не достигается).
# public static float3 insideUnitSphere { get; }
insideUnitSphere: Случайная точка внутри единичной сферы (равномерно по объёму).
# public static float3 onUnitSphere { get; }
onUnitSphere: Случайная точка на поверхности единичной сферы.
# public static float2 insideUnitCircle { get; }
insideUnitCircle: Случайная точка внутри единичного круга.
# public static float2 onUnitCircle { get; }
onUnitCircle: Случайная точка на единичной окружности.
# public static quaternion rotationUniform { get; }
rotationUniform: Равномерно распределённый случайный поворот (метод Шумейкера).
# public static quaternion rotation { get; }
rotation: Случайный поворот (то же, что `rotationUniform`).
# public static void InitState(int seed)
# public void InitState(uint seed = 0x6E624EB7u)
InitState: Статический `Random.InitState(int seed)` заново засевает общий генератор: одинаковое зерно даёт одинаковую последовательность. Метод экземпляра `rng.InitState(uint seed)` засевает этот генератор (зерно не должно быть нулём, иначе `ArgumentException`).
# public static float Range(float min, float max)
# public static int Range(int minInclusive, int maxExclusive)
Range: Случайное число из общего генератора: `Range(float, float)` — от `min` до `max` (максимум практически не достигается), `Range(int, int)` — целое от `minInclusive` (включительно) до `maxExclusive` (исключительно).
# public static Color ColorHSV()
# public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax, float alphaMin, float alphaMax)
ColorHSV: Случайный цвет по диапазонам оттенка, насыщенности, яркости и альфы (каждая `0..1`); пропущенные диапазоны — полный диапазон для оттенка, насыщенности и яркости и альфа `1`.
# public uint state
state: Состояние генератора xorshift32; у засеянного генератора никогда не равно нулю. Его можно сохранить и восстановить, чтобы повторить последовательность.
# public Random(uint seed = 0x6E624EB7u)
.ctor: Создаёт генератор с ненулевым зерном `seed` (ноль вызывает `ArgumentException`). Выражение `new Random()` без аргумента этот конструктор не вызывает и даёт незасеянный генератор — передавайте зерно явно.
# public static Random CreateFromIndex(uint index)
CreateFromIndex: Генератор для элемента `index` параллельного задания: индекс хешируется, поэтому соседние индексы дают несвязанные последовательности. Допустим любой индекс, кроме `uint.MaxValue`.
# public bool NextBool()
NextBool: Случайный `bool`.
NextBool2: Случайный `bool2` (компоненты независимы).
NextBool3: Случайный `bool3`.
NextBool4: Случайный `bool4`.
# public int NextInt()
# public int NextInt(int max)
# public int NextInt(int min, int max)
NextInt: Случайное `int`: без аргументов — во всём диапазоне `int`, `NextInt(max)` — от `0` до `max − 1`, `NextInt(min, max)` — от `min` до `max − 1` (`min <= max`).
NextInt2: Случайный `int2` с теми же вариантами диапазона, что у `NextInt` (границы — `int2`, покомпонентно).
NextInt3: Случайный `int3` с теми же вариантами диапазона (границы — `int3`).
NextInt4: Случайный `int4` с теми же вариантами диапазона (границы — `int4`).
# public uint NextUInt()
# public uint NextUInt(uint min, uint max)
NextUInt: Случайное `uint`: без аргументов — от `0` до `uint.MaxValue − 1`, `NextUInt(max)` — от `0` до `max − 1`, `NextUInt(min, max)` — от `min` до `max − 1`.
NextUInt2: Случайный `uint2` с теми же вариантами диапазона, что у `NextUInt`.
NextUInt3: Случайный `uint3` с теми же вариантами диапазона.
NextUInt4: Случайный `uint4` с теми же вариантами диапазона.
# public float NextFloat()
# public float NextFloat(float max)
# public float NextFloat(float min, float max)
NextFloat: Случайное `float` в `[0, 1)`, в `[0, max)` или в `[min, max)`.
# public float3 NextFloat3(float3 min, float3 max)
NextFloat2: Случайный `float2` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно (число в качестве границы превращается в вектор).
NextFloat3: Случайный `float3` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно — например, точка в коробке `NextFloat3(min, max)`.
NextFloat4: Случайный `float4` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно.
NextDouble: Случайное `double` в `[0, 1)`, `[0, max)` или `[min, max)`.
NextDouble2: Случайный `double2` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно.
NextDouble3: Случайный `double3` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно.
NextDouble4: Случайный `double4` в `[0, 1)`, `[0, max)` или `[min, max)` покомпонентно.
# public float2 NextFloat2Direction()
NextFloat2Direction: Случайное единичное направление на плоскости (равномерно по окружности).
NextDouble2Direction: Случайное единичное направление на плоскости типа `double2`.
# public float3 NextFloat3Direction()
NextFloat3Direction: Случайное единичное направление в пространстве (равномерно по сфере).
NextDouble3Direction: Случайное единичное направление в пространстве типа `double3`.
# public quaternion NextQuaternionRotation()
NextQuaternionRotation: Равномерно распределённый случайный поворот (`value.w >= 0`).
