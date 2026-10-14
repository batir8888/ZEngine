@@ PrismEngine.Vector2
# struct Vector2
summary: Двумерный вектор с компонентами `float` (`x`, `y`): точка или направление на плоскости, координаты 2D-физики, UI и тайлмапов.
remarks: Оператор `==` сравнивает с допуском (квадрат расстояния меньше `1e-10`), а `Equals` — строго по компонентам. `normalized` и `Normalize()` для вектора короче `kEpsilon` дают `Vector2.zero`. Неявно приводится к `Vector3` (`z = 0`) и `Vector4` (`z = w = 0`).
example: Движение по плоскости и плавное следование
```csharp
using PrismEngine;

public class TopDownMover : MonoBehaviour
{
    public float speed = 4f;
    public Vector2 target;
    Vector2 velocity;

    void Update()
    {
        // Ввод по осям; ClampMagnitude не даёт ускоряться по диагонали.
        var input = new Vector2(Input.GetAxis("Horizontal"), Input.GetAxis("Vertical"));
        input = Vector2.ClampMagnitude(input, 1f);

        Vector2 pos = transform.position;           // Vector3 -> Vector2: z отбрасывается
        pos += input * (speed * Time.deltaTime);

        // Плавно подтягиваем объект к цели за ~0.3 с.
        pos = Vector2.SmoothDamp(pos, target, ref velocity, 0.3f);
        transform.position = pos;                   // Vector2 -> Vector3: z = 0
    }
}
```
members:
# public Vector2(float x, float y)
.ctor: Создаёт вектор с компонентами `x` и `y`.
# public float x
x: X-компонента вектора.
# public float y
y: Y-компонента вектора.
# public const float kEpsilon = 1E-05f
kEpsilon: Малое значение (`1e-5`), используемое как порог при нормализации.
# public const float kEpsilonNormalSqrt = 1E-15f
kEpsilonNormalSqrt: Малое значение (`1e-15`) — порог квадрата длины в `Angle`/`SignedAngle`.
# public static Vector2 zero { get; }
zero: Вектор `(0, 0)`.
# public static Vector2 one { get; }
one: Вектор `(1, 1)`.
# public static Vector2 up { get; }
up: Вектор `(0, 1)`.
# public static Vector2 down { get; }
down: Вектор `(0, -1)`.
# public static Vector2 left { get; }
left: Вектор `(-1, 0)`.
# public static Vector2 right { get; }
right: Вектор `(1, 0)`.
# public static Vector2 positiveInfinity { get; }
positiveInfinity: Вектор `(+∞, +∞)`.
# public static Vector2 negativeInfinity { get; }
negativeInfinity: Вектор `(−∞, −∞)`.
# public float this[int i] { get; set; }
this[]: Доступ к компоненте по индексу: `0` — `x`, `1` — `y`; другой индекс вызывает `IndexOutOfRangeException`.
# public float magnitude { get; }
magnitude: Длина вектора `√(x² + y²)`.
# public float sqrMagnitude { get; }
sqrMagnitude: Квадрат длины вектора; дешевле `magnitude`, подходит для сравнения расстояний.
# public Vector2 normalized { get; }
normalized: Единичный вектор того же направления; `Vector2.zero`, если длина не больше `kEpsilon`. Сам вектор не меняется.
# public void Set(float newX, float newY)
Set: Задаёт обе компоненты за один вызов.
# public void Normalize()
Normalize: Нормализует вектор на месте (`Vector2.zero`, если длина не больше `kEpsilon`).
# public void Scale(Vector2 scale)
# public static Vector2 Scale(Vector2 a, Vector2 b)
Scale: Покомпонентно умножает вектор. Метод экземпляра изменяет вектор на месте, статический возвращает новый `(a.x*b.x, a.y*b.y)`.
# public static float Dot(Vector2 a, Vector2 b)
Dot: Скалярное произведение `a.x*b.x + a.y*b.y`.
# public static float Distance(Vector2 a, Vector2 b)
Distance: Расстояние между точками `a` и `b`, то есть `(a - b).magnitude`.
# public static float Magnitude(Vector2 v)
Magnitude: Длина вектора `v` (то же, что `v.magnitude`).
# public static float SqrMagnitude(Vector2 v)
SqrMagnitude: Квадрат длины вектора `v` (то же, что `v.sqrMagnitude`).
# public static Vector2 Lerp(Vector2 a, Vector2 b, float t)
Lerp: Линейная интерполяция от `a` к `b`; `t` зажимается в `[0, 1]`.
# public static Vector2 LerpUnclamped(Vector2 a, Vector2 b, float t)
LerpUnclamped: Линейная интерполяция `a + (b - a) * t` без ограничения `t` (допускает экстраполяцию).
# public static Vector2 MoveTowards(Vector2 current, Vector2 target, float maxDistanceDelta)
MoveTowards: Сдвигает `current` к `target` не более чем на `maxDistanceDelta` за вызов, не перелетая цель; отрицательное значение отдаляет от цели.
# public static Vector2 Reflect(Vector2 inDirection, Vector2 inNormal)
Reflect: Отражает направление `inDirection` от поверхности с нормалью `inNormal` (нормаль должна быть единичной).
# public static Vector2 Perpendicular(Vector2 inDirection)
Perpendicular: Вектор, повёрнутый на 90° против часовой стрелки: `(-y, x)`.
# public static float Angle(Vector2 from, Vector2 to)
Angle: Угол между векторами в градусах, `0..180`; `0`, если один из векторов нулевой.
# public static float SignedAngle(Vector2 from, Vector2 to)
SignedAngle: Угол от `from` к `to` в градусах со знаком (положительный — против часовой стрелки).
# public static Vector2 Min(Vector2 a, Vector2 b)
Min: Покомпонентный минимум двух векторов.
# public static Vector2 Max(Vector2 a, Vector2 b)
Max: Покомпонентный максимум двух векторов.
# public static Vector2 ClampMagnitude(Vector2 v, float maxLength)
ClampMagnitude: Возвращает вектор того же направления с длиной не больше `maxLength`; короткий вектор возвращается без изменений.
# public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime)
# public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime, float maxSpeed)
# public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
SmoothDamp: Плавно приближает `current` к `target` пружинным демпфированием; `currentVelocity` хранится между вызовами (обновляется методом), `smoothTime` — примерное время сближения в секундах (минимум `0.0001`), `maxSpeed` ограничивает скорость (по умолчанию без ограничения), `deltaTime` по умолчанию `Time.deltaTime`.
# public static Vector2 operator +(Vector2 a, Vector2 b)
operator Addition: Покомпонентная сумма `a + b`.
# public static Vector2 operator -(Vector2 a, Vector2 b)
operator Subtraction: Покомпонентная разность `a - b`.
# public static Vector2 operator *(Vector2 a, Vector2 b)
# public static Vector2 operator *(Vector2 a, float d)
# public static Vector2 operator *(float d, Vector2 a)
operator Multiply: Умножение: `Vector2 * Vector2` — покомпонентное, `Vector2 * float` и `float * Vector2` — масштабирование всех компонент.
# public static Vector2 operator /(Vector2 a, Vector2 b)
# public static Vector2 operator /(Vector2 a, float d)
operator Division: Деление: `Vector2 / Vector2` — покомпонентное, `Vector2 / float` — все компоненты на число.
# public static Vector2 operator -(Vector2 a)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static bool operator ==(Vector2 a, Vector2 b)
operator Equality: Приблизительное равенство: `true`, если квадрат расстояния между векторами меньше `1e-10`.
# public static bool operator !=(Vector2 a, Vector2 b)
operator Inequality: Отрицание `==` (приблизительное сравнение).
# public static implicit operator Vector3(Vector2 v)
# public static implicit operator Vector4(Vector2 v)
operator Implicit: Неявное преобразование в `Vector3` (`z = 0`) и в `Vector4` (`z = 0`, `w = 0`).
# public bool Equals(Vector2 o)
# public override bool Equals(object? obj)
Equals: Точное сравнение по компонентам (в отличие от `==`, без допуска).
# public override int GetHashCode()
GetHashCode: Хэш-код по компонентам `x` и `y`.
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(x, y)`; без формата компоненты выводятся по шаблону `0.##` с инвариантной культурой, можно передать свой формат и провайдер.

@@ PrismEngine.Vector3
# struct Vector3
summary: Трёхмерный вектор с компонентами `float` (`x`, `y`, `z`): позиции, направления, скорости, масштабы. Система координат левосторонняя, `forward` — `+Z`, `up` — `+Y`.
remarks: Скалярное и векторное произведения, `+ - *`, `Lerp` и `Normalize` считаются на SIMD-регистрах. Операторов `Vector3 * Vector3` и `Vector3 / Vector3` нет — для покомпонентного умножения используйте `Vector3.Scale`. `==` сравнивает с допуском, `Equals` — строго. Неявно приводится к `Vector2` (отбрасывается `z`) и `Vector4` (`w = 0`).
example: Движение к цели и поворот вектора
```csharp
using PrismEngine;

public class Chase : MonoBehaviour
{
    public Transform target;
    public float speed = 3f;
    public float stopDistance = 1.5f;
    Vector3 velocity;

    void Update()
    {
        Vector3 toTarget = target.position - transform.position;
        if (toTarget.magnitude > stopDistance)
        {
            // Равномерное движение с ограничением шага.
            transform.position = Vector3.MoveTowards(transform.position, target.position, speed * Time.deltaTime);
        }
        // Угол между направлением взгляда и целью.
        float angle = Vector3.Angle(transform.forward, toTarget);
        Debug.Log($"до цели {toTarget.magnitude:0.0} м, угол {angle:0}°");
    }

    void LateUpdate()
    {
        // Камера-подобное плавное следование за точкой над целью.
        Vector3 goal = target.position + Vector3.up * 2f;
        transform.position = Vector3.SmoothDamp(transform.position, goal, ref velocity, 0.25f);
    }
}
```
example: Скольжение вдоль поверхности
```csharp
using PrismEngine;

public class Slide : MonoBehaviour
{
    // Проекция скорости на плоскость поверхности и отражение от неё.
    public static Vector3 AlongSurface(Vector3 velocity, Vector3 surfaceNormal)
        => Vector3.ProjectOnPlane(velocity, surfaceNormal);

    public static Vector3 Bounce(Vector3 velocity, Vector3 surfaceNormal)
        => Vector3.Reflect(velocity, surfaceNormal.normalized);
}
```
members:
# public Vector3(float x, float y, float z)
# public Vector3(float x, float y)
.ctor: Создаёт вектор: `Vector3(x, y, z)` задаёт все компоненты, `Vector3(x, y)` — `z = 0`.
# public float x
x: X-компонента вектора.
# public float y
y: Y-компонента вектора.
# public float z
z: Z-компонента вектора.
# public const float kEpsilon = 1E-05f
kEpsilon: Малое значение (`1e-5`), порог длины при нормализации.
# public const float kEpsilonNormalSqrt = 1E-15f
kEpsilonNormalSqrt: Малое значение (`1e-15`) — порог квадрата длины в `Angle`, `Slerp`, `Project` и др.
# public static Vector3 zero { get; }
zero: Вектор `(0, 0, 0)`.
# public static Vector3 one { get; }
one: Вектор `(1, 1, 1)`.
# public static Vector3 up { get; }
up: Вектор `(0, 1, 0)`.
# public static Vector3 down { get; }
down: Вектор `(0, -1, 0)`.
# public static Vector3 left { get; }
left: Вектор `(-1, 0, 0)`.
# public static Vector3 right { get; }
right: Вектор `(1, 0, 0)`.
# public static Vector3 forward { get; }
forward: Вектор `(0, 0, 1)`.
# public static Vector3 back { get; }
back: Вектор `(0, 0, -1)`.
# public static Vector3 positiveInfinity { get; }
positiveInfinity: Вектор `(+∞, +∞, +∞)`.
# public static Vector3 negativeInfinity { get; }
negativeInfinity: Вектор `(−∞, −∞, −∞)`.
# public float this[int i] { get; set; }
this[]: Доступ к компоненте по индексу: `0` — `x`, `1` — `y`, `2` — `z`; другой индекс вызывает `IndexOutOfRangeException`.
# public float magnitude { get; }
magnitude: Длина вектора `√(x² + y² + z²)`.
# public float sqrMagnitude { get; }
sqrMagnitude: Квадрат длины вектора; дешевле `magnitude`, подходит для сравнения расстояний.
# public Vector3 normalized { get; }
normalized: Единичный вектор того же направления; `Vector3.zero`, если длина не больше `kEpsilon`. Сам вектор не меняется.
# public void Set(float newX, float newY, float newZ)
Set: Задаёт все три компоненты за один вызов.
# public void Normalize()
# public static Vector3 Normalize(Vector3 v)
Normalize: Метод экземпляра нормализует вектор на месте, статический возвращает нормализованную копию; для очень короткого вектора результат — `Vector3.zero`.
# public void Scale(Vector3 scale)
# public static Vector3 Scale(Vector3 a, Vector3 b)
Scale: Покомпонентное умножение. Метод экземпляра изменяет вектор на месте, статический возвращает новый вектор.
# public static float Dot(Vector3 a, Vector3 b)
Dot: Скалярное произведение двух векторов.
# public static Vector3 Cross(Vector3 a, Vector3 b)
Cross: Векторное произведение `a × b` (для левосторонней системы направление по правилу левой руки).
# public static float Distance(Vector3 a, Vector3 b)
Distance: Расстояние между точками `a` и `b`.
# public static float Magnitude(Vector3 v)
Magnitude: Длина вектора `v` (то же, что `v.magnitude`).
# public static float SqrMagnitude(Vector3 v)
SqrMagnitude: Квадрат длины вектора `v` (то же, что `v.sqrMagnitude`).
# public static float Angle(Vector3 from, Vector3 to)
Angle: Угол между векторами в градусах, `0..180`; `0`, если один из векторов нулевой.
# public static float SignedAngle(Vector3 from, Vector3 to, Vector3 axis)
SignedAngle: Угол от `from` к `to` в градусах со знаком, измеряемый вокруг оси `axis`; знак `+`, если векторное произведение сонаправлено с осью (и при нулевом произведении).
# public static Vector3 Lerp(Vector3 a, Vector3 b, float t)
Lerp: Линейная интерполяция от `a` к `b`; `t` зажимается в `[0, 1]`.
# public static Vector3 LerpUnclamped(Vector3 a, Vector3 b, float t)
LerpUnclamped: Линейная интерполяция `a + (b - a) * t` без ограничения `t`.
# public static Vector3 MoveTowards(Vector3 current, Vector3 target, float maxDistanceDelta)
MoveTowards: Сдвигает `current` к `target` не более чем на `maxDistanceDelta`, не перелетая цель; отрицательное значение отдаляет от цели.
# public static Vector3 Slerp(Vector3 a, Vector3 b, float t)
Slerp: Сферическая интерполяция: направление поворачивается по дуге, длина интерполируется линейно; `t` зажимается в `[0, 1]`. Для почти нулевых векторов — линейная интерполяция.
# public static Vector3 SlerpUnclamped(Vector3 a, Vector3 b, float t)
SlerpUnclamped: То же, что `Slerp`, но `t` не ограничивается (допускает экстраполяцию).
# public static Vector3 RotateTowards(Vector3 current, Vector3 target, float maxRadiansDelta, float maxMagnitudeDelta)
RotateTowards: Поворачивает `current` к направлению `target` не более чем на `maxRadiansDelta` радиан и изменяет длину не более чем на `maxMagnitudeDelta`.
# public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime)
# public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime, float maxSpeed)
# public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
SmoothDamp: Плавно приближает `current` к `target` пружинным демпфированием; `currentVelocity` хранится между вызовами (обновляется методом), `smoothTime` — примерное время сближения в секундах (минимум `0.0001`), `maxSpeed` ограничивает скорость (по умолчанию без ограничения), `deltaTime` по умолчанию `Time.deltaTime`.
# public static Vector3 Min(Vector3 a, Vector3 b)
Min: Покомпонентный минимум двух векторов.
# public static Vector3 Max(Vector3 a, Vector3 b)
Max: Покомпонентный максимум двух векторов.
# public static Vector3 ClampMagnitude(Vector3 v, float maxLength)
ClampMagnitude: Возвращает вектор того же направления с длиной не больше `maxLength`; короткий вектор возвращается без изменений.
# public static Vector3 Project(Vector3 v, Vector3 onNormal)
Project: Проекция вектора `v` на направление `onNormal`; `Vector3.zero`, если `onNormal` почти нулевой.
# public static Vector3 ProjectOnPlane(Vector3 v, Vector3 planeNormal)
ProjectOnPlane: Проекция вектора `v` на плоскость с нормалью `planeNormal` (составляющая, перпендикулярная нормали); `v` без изменений при почти нулевой нормали.
# public static Vector3 Reflect(Vector3 inDirection, Vector3 inNormal)
Reflect: Отражает направление `inDirection` от поверхности с нормалью `inNormal` (нормаль должна быть единичной).
# public static void OrthoNormalize(ref Vector3 normal, ref Vector3 tangent)
# public static void OrthoNormalize(ref Vector3 normal, ref Vector3 tangent, ref Vector3 binormal)
OrthoNormalize: Делает векторы единичными и взаимно перпендикулярными (Грам — Шмидт); `normal` сохраняет направление, `tangent` (и `binormal`) ортогонализируются к нему. Векторы изменяются на месте.
# public static Vector3 operator +(Vector3 a, Vector3 b)
operator Addition: Покомпонентная сумма `a + b`.
# public static Vector3 operator -(Vector3 a, Vector3 b)
operator Subtraction: Покомпонентная разность `a - b`.
# public static Vector3 operator -(Vector3 a)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static Vector3 operator *(Vector3 a, float d)
# public static Vector3 operator *(float d, Vector3 a)
operator Multiply: Умножение вектора на число (`Vector3 * float` и `float * Vector3`) — все компоненты умножаются на `d`.
# public static Vector3 operator /(Vector3 a, float d)
operator Division: Деление всех компонент вектора на число `d`.
# public static bool operator ==(Vector3 a, Vector3 b)
operator Equality: Приблизительное равенство: `true`, если квадрат расстояния между векторами меньше `1e-10`.
# public static bool operator !=(Vector3 a, Vector3 b)
operator Inequality: Отрицание `==` (приблизительное сравнение).
# public static implicit operator Vector2(Vector3 v)
# public static implicit operator Vector4(Vector3 v)
operator Implicit: Неявное преобразование в `Vector2` (отбрасывается `z`) и в `Vector4` (`w = 0`).
# public bool Equals(Vector3 o)
# public override bool Equals(object? obj)
Equals: Точное сравнение по компонентам (в отличие от `==`, без допуска).
# public override int GetHashCode()
GetHashCode: Хэш-код по компонентам `x`, `y`, `z`.
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(x, y, z)`; без формата компоненты выводятся по шаблону `0.##` с инвариантной культурой, можно передать свой формат и провайдер.

@@ PrismEngine.Vector4
# struct Vector4
summary: Четырёхмерный вектор с компонентами `float` (`x`, `y`, `z`, `w`): однородные координаты, цвета-векторы, параметры шейдеров.
remarks: Неявно приводится к `Vector2` и `Vector3` (лишние компоненты отбрасываются), а `Vector2`/`Vector3` — к `Vector4` (недостающие компоненты равны `0`). Для `Color` существуют неявные преобразования в обе стороны (`x,y,z,w` ↔ `r,g,b,a`). `==` сравнивает с допуском, `Equals` — строго.
members:
# public Vector4(float x, float y, float z, float w)
# public Vector4(float x, float y, float z)
# public Vector4(float x, float y)
.ctor: Создаёт вектор: `Vector4(x, y, z, w)` задаёт все компоненты, `Vector4(x, y, z)` — `w = 0`, `Vector4(x, y)` — `z = w = 0`.
# public float x
x: X-компонента вектора.
# public float y
y: Y-компонента вектора.
# public float z
z: Z-компонента вектора.
# public float w
w: W-компонента вектора.
# public const float kEpsilon = 1E-05f
kEpsilon: Малое значение (`1e-5`), порог длины при нормализации.
# public static Vector4 zero { get; }
zero: Вектор `(0, 0, 0, 0)`.
# public static Vector4 one { get; }
one: Вектор `(1, 1, 1, 1)`.
# public static Vector4 positiveInfinity { get; }
positiveInfinity: Вектор со всеми компонентами `+∞`.
# public static Vector4 negativeInfinity { get; }
negativeInfinity: Вектор со всеми компонентами `−∞`.
# public float this[int i] { get; set; }
this[]: Доступ к компоненте по индексу `0..3` (`x`, `y`, `z`, `w`); другой индекс вызывает `IndexOutOfRangeException`.
# public float magnitude { get; }
magnitude: Длина вектора `√(x² + y² + z² + w²)`.
# public float sqrMagnitude { get; }
sqrMagnitude: Квадрат длины вектора.
# public Vector4 normalized { get; }
normalized: Единичный вектор того же направления; `Vector4.zero`, если длина не больше `kEpsilon`. Сам вектор не меняется.
# public void Set(float newX, float newY, float newZ, float newW)
Set: Задаёт все четыре компоненты за один вызов.
# public void Normalize()
# public static Vector4 Normalize(Vector4 v)
Normalize: Метод экземпляра нормализует вектор на месте, статический возвращает нормализованную копию; для очень короткого вектора результат — `Vector4.zero`.
# public void Scale(Vector4 scale)
# public static Vector4 Scale(Vector4 a, Vector4 b)
Scale: Покомпонентное умножение. Метод экземпляра изменяет вектор на месте, статический возвращает новый вектор.
# public static float Dot(Vector4 a, Vector4 b)
Dot: Скалярное произведение двух векторов (по четырём компонентам).
# public static float Distance(Vector4 a, Vector4 b)
Distance: Расстояние между точками `a` и `b`.
# public static float Magnitude(Vector4 v)
Magnitude: Длина вектора `v` (то же, что `v.magnitude`).
# public static float SqrMagnitude(Vector4 v)
SqrMagnitude: Квадрат длины вектора `v`.
# public static Vector4 Lerp(Vector4 a, Vector4 b, float t)
Lerp: Линейная интерполяция от `a` к `b`; `t` зажимается в `[0, 1]`.
# public static Vector4 LerpUnclamped(Vector4 a, Vector4 b, float t)
LerpUnclamped: Линейная интерполяция без ограничения `t`.
# public static Vector4 MoveTowards(Vector4 current, Vector4 target, float maxDistanceDelta)
MoveTowards: Сдвигает `current` к `target` не более чем на `maxDistanceDelta`, не перелетая цель.
# public static Vector4 Min(Vector4 a, Vector4 b)
Min: Покомпонентный минимум двух векторов.
# public static Vector4 Max(Vector4 a, Vector4 b)
Max: Покомпонентный максимум двух векторов.
# public static Vector4 Project(Vector4 a, Vector4 b)
Project: Проекция вектора `a` на вектор `b`: `b * (a·b / b·b)`; для нулевого `b` результат не определён (NaN).
# public static Vector4 operator +(Vector4 a, Vector4 b)
operator Addition: Покомпонентная сумма `a + b`.
# public static Vector4 operator -(Vector4 a, Vector4 b)
operator Subtraction: Покомпонентная разность `a - b`.
# public static Vector4 operator -(Vector4 a)
operator UnaryNegation: Вектор с обратным знаком компонент.
# public static Vector4 operator *(Vector4 a, float d)
# public static Vector4 operator *(float d, Vector4 a)
operator Multiply: Умножение вектора на число (`Vector4 * float` и `float * Vector4`).
# public static Vector4 operator /(Vector4 a, float d)
operator Division: Деление всех компонент вектора на число `d`.
# public static bool operator ==(Vector4 a, Vector4 b)
operator Equality: Приблизительное равенство: `true`, если квадрат расстояния между векторами меньше `1e-10`.
# public static bool operator !=(Vector4 a, Vector4 b)
operator Inequality: Отрицание `==` (приблизительное сравнение).
# public static implicit operator Vector2(Vector4 v)
# public static implicit operator Vector3(Vector4 v)
operator Implicit: Неявное преобразование в `Vector2` (берутся `x`, `y`) и в `Vector3` (берутся `x`, `y`, `z`).
# public bool Equals(Vector4 o)
# public override bool Equals(object? obj)
Equals: Точное сравнение по компонентам (в отличие от `==`, без допуска).
# public override int GetHashCode()
GetHashCode: Хэш-код по четырём компонентам.
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(x, y, z, w)`; без формата компоненты выводятся по шаблону `0.##` с инвариантной культурой, можно передать свой формат и провайдер.

@@ PrismEngine.Vector2Int
# struct Vector2Int
summary: Двумерный вектор с целочисленными компонентами: координаты ячеек сетки и тайлмапов, размеры в клетках.
remarks: Набор операций минимален: сложение, вычитание, умножение на `int`, сравнение и неявное преобразование в `Vector2`. `RoundToInt` округляет к ближайшему чётному (`MathF.Round`: `0.5 → 0`, `1.5 → 2`).
members:
# public Vector2Int(int x, int y)
.ctor: Создаёт вектор с целыми компонентами `x` и `y`.
# public int x
x: X-компонента вектора.
# public int y
y: Y-компонента вектора.
# public static Vector2Int zero { get; }
zero: Вектор `(0, 0)`.
# public static Vector2Int one { get; }
one: Вектор `(1, 1)`.
# public static Vector2Int up { get; }
up: Вектор `(0, 1)`.
# public static Vector2Int down { get; }
down: Вектор `(0, -1)`.
# public static Vector2Int left { get; }
left: Вектор `(-1, 0)`.
# public static Vector2Int right { get; }
right: Вектор `(1, 0)`.
# public static Vector2Int operator +(Vector2Int a, Vector2Int b)
operator Addition: Покомпонентная сумма `a + b`.
# public static Vector2Int operator -(Vector2Int a, Vector2Int b)
operator Subtraction: Покомпонентная разность `a - b`.
# public static Vector2Int operator *(Vector2Int a, int d)
operator Multiply: Умножение обеих компонент на целое число `d`.
# public static bool operator ==(Vector2Int a, Vector2Int b)
operator Equality: `true`, если обе компоненты равны.
# public static bool operator !=(Vector2Int a, Vector2Int b)
operator Inequality: `true`, если хотя бы одна компонента отличается.
# public static implicit operator Vector2(Vector2Int v)
operator Implicit: Неявное преобразование в `Vector2` с теми же значениями компонент.
# public static Vector2Int RoundToInt(Vector2 v)
RoundToInt: Округляет компоненты `Vector2` к ближайшему целому (при равном расстоянии — к чётному).
# public static Vector2Int FloorToInt(Vector2 v)
FloorToInt: Округляет компоненты `Vector2` вниз (к `−∞`).
# public bool Equals(Vector2Int o)
# public override bool Equals(object? obj)
Equals: Сравнение с другим `Vector2Int` (или объектом) по обеим компонентам.
# public override int GetHashCode()
GetHashCode: Хэш-код по компонентам `x` и `y`.
# public override string ToString()
ToString: Строка вида `(x, y)`.

@@ PrismEngine.Vector3Int
# struct Vector3Int
summary: Трёхмерный вектор с целочисленными компонентами: координаты ячеек `Tilemap`/`Grid`, размеры в клетках.
remarks: Набор операций минимален: сложение, вычитание, умножение на `int`, сравнение, неявное преобразование в `Vector3` и явное в `Vector2Int` (отбрасывает `z`). `RoundToInt` округляет к ближайшему чётному.
members:
# public Vector3Int(int x, int y, int z = 0)
.ctor: Создаёт вектор с целыми компонентами; `z` по умолчанию `0`.
# public int x
x: X-компонента вектора.
# public int y
y: Y-компонента вектора.
# public int z
z: Z-компонента вектора.
# public static Vector3Int zero { get; }
zero: Вектор `(0, 0, 0)`.
# public static Vector3Int one { get; }
one: Вектор `(1, 1, 1)`.
# public static Vector3Int up { get; }
up: Вектор `(0, 1, 0)`.
# public static Vector3Int down { get; }
down: Вектор `(0, -1, 0)`.
# public static Vector3Int left { get; }
left: Вектор `(-1, 0, 0)`.
# public static Vector3Int right { get; }
right: Вектор `(1, 0, 0)`.
# public static Vector3Int operator +(Vector3Int a, Vector3Int b)
operator Addition: Покомпонентная сумма `a + b`.
# public static Vector3Int operator -(Vector3Int a, Vector3Int b)
operator Subtraction: Покомпонентная разность `a - b`.
# public static Vector3Int operator *(Vector3Int a, int d)
operator Multiply: Умножение всех компонент на целое число `d`.
# public static bool operator ==(Vector3Int a, Vector3Int b)
operator Equality: `true`, если все три компоненты равны.
# public static bool operator !=(Vector3Int a, Vector3Int b)
operator Inequality: `true`, если хотя бы одна компонента отличается.
# public static implicit operator Vector3(Vector3Int v)
operator Implicit: Неявное преобразование в `Vector3` с теми же значениями компонент.
# public static explicit operator Vector2Int(Vector3Int v)
operator Explicit: Явное преобразование в `Vector2Int`: берутся `x` и `y`, `z` отбрасывается.
# public static Vector3Int RoundToInt(Vector3 v)
RoundToInt: Округляет компоненты `Vector3` к ближайшему целому (при равном расстоянии — к чётному).
# public static Vector3Int FloorToInt(Vector3 v)
FloorToInt: Округляет компоненты `Vector3` вниз (к `−∞`).
# public bool Equals(Vector3Int o)
# public override bool Equals(object? obj)
Equals: Сравнение с другим `Vector3Int` (или объектом) по всем компонентам.
# public override int GetHashCode()
GetHashCode: Хэш-код по компонентам `x`, `y`, `z`.
# public override string ToString()
ToString: Строка вида `(x, y, z)`.

@@ PrismEngine.Quaternion
# struct Quaternion
summary: Кватернион — представление поворота в 3D (компоненты `x`, `y`, `z`, `w`); так хранятся `Transform.rotation` и `Rigidbody.rotation`.
remarks: Система левосторонняя, углы Эйлера — в градусах, порядок применения `Z`, затем `X`, затем `Y` (как в Unity). Не изменяйте `x/y/z/w` напрямую без необходимости: для построения используйте `Euler`, `AngleAxis`, `LookRotation`. В отличие от Unity, `eulerAngles` доступно только для чтения — присваивайте `Quaternion.Euler(...)`. `==` сравнивает через `Dot`, а `Equals` — строго по компонентам; `q` и `-q` задают один и тот же поворот, но `==` для них даёт `false`.
example: Поворот к цели и накопление поворотов
```csharp
using PrismEngine;

public class TurnToTarget : MonoBehaviour
{
    public Transform target;
    public float degreesPerSecond = 180f;

    void Update()
    {
        // Куда смотреть: направление на цель, верх мира — Vector3.up.
        Vector3 dir = target.position - transform.position;
        Quaternion want = Quaternion.LookRotation(dir, Vector3.up);

        // Равномерный поворот с ограничением угловой скорости.
        transform.rotation = Quaternion.RotateTowards(transform.rotation, want, degreesPerSecond * Time.deltaTime);

        // Плавное смешивание: Slerp зажимает t в [0, 1].
        // transform.rotation = Quaternion.Slerp(transform.rotation, want, 5f * Time.deltaTime);
    }

    void Spin()
    {
        // Порядок как у матриц: поворот справа применяется первым.
        Quaternion yaw = Quaternion.AngleAxis(30f, Vector3.up);
        Quaternion pitch = Quaternion.Euler(15f, 0f, 0f);
        transform.rotation = yaw * pitch;
        Vector3 forward = transform.rotation * Vector3.forward;   // поворот вектора
        Debug.Log(forward);
    }
}
```
members:
# public Quaternion(float x, float y, float z, float w)
.ctor: Создаёт кватернион из четырёх компонент (без нормализации); для задания поворота используйте `Euler`, `AngleAxis` и т. п.
# public float x
x: X-компонента (мнимая часть).
# public float y
y: Y-компонента (мнимая часть).
# public float z
z: Z-компонента (мнимая часть).
# public float w
w: W-компонента (скалярная часть).
# public const float kEpsilon = 1E-06f
kEpsilon: Малое значение (`1e-6`), используемое при сравнении кватернионов.
# public static Quaternion identity { get; }
identity: Кватернион «без поворота» `(0, 0, 0, 1)`.
# public float this[int i] { get; set; }
this[]: Доступ к компоненте по индексу `0..3` (`x`, `y`, `z`, `w`); другой индекс вызывает `IndexOutOfRangeException`.
# public Quaternion normalized { get; }
normalized: Нормализованная копия кватерниона; `identity`, если длина почти нулевая.
# public Vector3 eulerAngles { get; }
eulerAngles: Поворот в углах Эйлера (градусы, каждая компонента `0..360`, порядок `Z`, `X`, `Y`). Только чтение.
# public void Set(float newX, float newY, float newZ, float newW)
Set: Задаёт все четыре компоненты за один вызов.
# public static Quaternion operator *(Quaternion a, Quaternion b)
# public static Vector3 operator *(Quaternion q, Vector3 v)
operator Multiply: `Quaternion * Quaternion` — композиция поворотов (при применении `a * b` сначала действует `b`, потом `a`); `Quaternion * Vector3` — поворот вектора кватернионом.
# public static bool operator ==(Quaternion a, Quaternion b)
operator Equality: Приблизительное равенство: `true`, если `Dot(a, b) > 1 - kEpsilon` (то есть повороты почти совпадают).
# public static bool operator !=(Quaternion a, Quaternion b)
operator Inequality: Отрицание `==`.
# public static float Dot(Quaternion a, Quaternion b)
Dot: Скалярное произведение кватернионов; близко к `1` у почти равных поворотов.
# public void Normalize()
# public static Quaternion Normalize(Quaternion q)
Normalize: Метод экземпляра нормализует кватернион на месте, статический возвращает нормализованную копию; при почти нулевой длине получается `identity`.
# public static Quaternion Inverse(Quaternion q)
Inverse: Обратный поворот (сопряжённый, делённый на квадрат длины); `identity` для нулевого кватерниона.
# public static Quaternion AngleAxis(float angle, Vector3 axis)
AngleAxis: Поворот на `angle` градусов вокруг оси `axis` (ось нормализуется автоматически).
# public void ToAngleAxis(out float angle, out Vector3 axis)
ToAngleAxis: Раскладывает поворот на угол в градусах (`0..180`, выбирается кратчайший путь) и ось; при нулевом повороте ось — `Vector3.right`.
# public static Quaternion Euler(float x, float y, float z)
# public static Quaternion Euler(Vector3 e)
Euler: Поворот по углам Эйлера в градусах: сначала вокруг `Z`, затем `X`, затем `Y`. Можно передать три числа или `Vector3`.
# public void SetEulerAngles(float x, float y, float z)
SetEulerAngles: Задаёт кватернион по углам Эйлера в градусах (то же, что `Euler(x, y, z)`).
# public static Quaternion LookRotation(Vector3 forward, Vector3 upwards)
# public static Quaternion LookRotation(Vector3 forward)
LookRotation: Поворот, у которого локальная ось `+Z` смотрит вдоль `forward`, а `+Y` ориентирован к `upwards` (по умолчанию `Vector3.up`); нулевой `forward` даёт `identity`.
# public void SetLookRotation(Vector3 view)
# public void SetLookRotation(Vector3 view, Vector3 up)
SetLookRotation: Записывает в кватернион результат `LookRotation(view)` либо `LookRotation(view, up)`.
# public static Quaternion FromToRotation(Vector3 fromDirection, Vector3 toDirection)
FromToRotation: Кратчайший поворот, переводящий направление `fromDirection` в `toDirection`; `identity`, если направления совпадают или одно из них нулевое.
# public void SetFromToRotation(Vector3 fromDirection, Vector3 toDirection)
SetFromToRotation: Записывает в кватернион результат `FromToRotation(fromDirection, toDirection)`.
# public static Quaternion Slerp(Quaternion a, Quaternion b, float t)
Slerp: Сферическая интерполяция по кратчайшему пути между поворотами; `t` зажимается в `[0, 1]`, результат нормализован.
# public static Quaternion SlerpUnclamped(Quaternion a, Quaternion b, float t)
SlerpUnclamped: То же, что `Slerp`, но `t` не ограничивается (допускает экстраполяцию).
# public static Quaternion Lerp(Quaternion a, Quaternion b, float t)
Lerp: Нормализованная линейная интерполяция по кратчайшему пути (дешевле `Slerp`, скорость неравномерна); `t` зажимается в `[0, 1]`.
# public static Quaternion LerpUnclamped(Quaternion a, Quaternion b, float t)
LerpUnclamped: То же, что `Lerp`, но `t` не ограничивается.
# public static Quaternion RotateTowards(Quaternion from, Quaternion to, float maxDegreesDelta)
RotateTowards: Поворачивает `from` к `to` не более чем на `maxDegreesDelta` градусов, не перелетая цель.
# public static float Angle(Quaternion a, Quaternion b)
Angle: Угол между двумя поворотами в градусах, `0..180`.
# public bool Equals(Quaternion o)
# public override bool Equals(object? obj)
Equals: Точное сравнение по четырём компонентам (в отличие от `==`).
# public override int GetHashCode()
GetHashCode: Хэш-код по четырём компонентам.
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(x, y, z, w)`; без формата компоненты выводятся по шаблону `0.###` с инвариантной культурой, можно передать свой формат и провайдер.

@@ PrismEngine.Matrix4x4
# struct Matrix4x4
summary: Матрица 4×4: аффинные преобразования (перенос, поворот, масштаб) и проекции камеры.
remarks: Соглашение «вектор-столбец» (`p' = M * p`): поле `m<строка><столбец>`, перенос лежит в `m03`, `m13`, `m23`. Поля хранятся по строкам. Матрицы проекции (`Perspective`, `Ortho`, `Frustum`, `LookAt`) следуют соглашениям OpenGL: камера смотрит вдоль `−Z`, глубина клипа `−1..1`. `Matrix4x4 * Vector3` оператора нет — используйте `MultiplyPoint3x4`, `MultiplyPoint` или `MultiplyVector`.
example: Матрица TRS и преобразование точек
```csharp
using PrismEngine;

public class MatrixDemo : MonoBehaviour
{
    void Start()
    {
        // Перенос * поворот * масштаб.
        Matrix4x4 m = Matrix4x4.TRS(new Vector3(1, 2, 3), Quaternion.Euler(0, 90, 0), new Vector3(2, 2, 2));

        Vector3 p = m.MultiplyPoint3x4(Vector3.forward);      // точка: учитывается перенос
        Vector3 d = m.MultiplyVector(Vector3.forward);        // направление: без переноса
        Vector3 back = m.inverse.MultiplyPoint3x4(p);         // обратно в исходное пространство
        Debug.Log($"{p} {d} {back}  позиция={m.GetPosition()} масштаб={m.lossyScale}");

        // Пакетное преобразование массива точек.
        var points = new Vector3[] { Vector3.zero, Vector3.one, Vector3.up };
        m.MultiplyPoints3x4(points, points);

        // Порядок как у математики: (A * B) применяет B первой.
        Matrix4x4 combined = Matrix4x4.Translate(Vector3.up) * Matrix4x4.Rotate(Quaternion.Euler(0, 0, 45));
        Debug.Log(combined.ValidTRS());
    }
}
```
members:
# public float m00
m00: Элемент матрицы: строка 0, столбец 0 (масштаб/поворот по оси X).
# public float m01
m01: Элемент матрицы: строка 0, столбец 1.
# public float m02
m02: Элемент матрицы: строка 0, столбец 2.
# public float m03
m03: Элемент матрицы: строка 0, столбец 3 (перенос по X).
# public float m10
m10: Элемент матрицы: строка 1, столбец 0.
# public float m11
m11: Элемент матрицы: строка 1, столбец 1 (масштаб/поворот по оси Y).
# public float m12
m12: Элемент матрицы: строка 1, столбец 2.
# public float m13
m13: Элемент матрицы: строка 1, столбец 3 (перенос по Y).
# public float m20
m20: Элемент матрицы: строка 2, столбец 0.
# public float m21
m21: Элемент матрицы: строка 2, столбец 1.
# public float m22
m22: Элемент матрицы: строка 2, столбец 2 (масштаб/поворот по оси Z).
# public float m23
m23: Элемент матрицы: строка 2, столбец 3 (перенос по Z).
# public float m30
m30: Элемент матрицы: строка 3, столбец 0.
# public float m31
m31: Элемент матрицы: строка 3, столбец 1.
# public float m32
m32: Элемент матрицы: строка 3, столбец 2.
# public float m33
m33: Элемент матрицы: строка 3, столбец 3 (для аффинных матриц равен `1`).
# public static Matrix4x4 identity { get; }
identity: Единичная матрица.
# public static Matrix4x4 zero { get; }
zero: Матрица, все элементы которой равны `0`.
# public float this[int row, int column] { get; set; }
this[]: Доступ к элементу по `[строка, столбец]` (`0..3`); индексы вне диапазона не проверяются.
# public bool isIdentity { get; }
isIdentity: `true`, если матрица в точности равна единичной.
# public Vector3 lossyScale { get; }
lossyScale: Масштаб, извлечённый как длины столбцов верхней левой части 3×3 (приблизителен при наличии скоса).
# public Quaternion rotation { get; }
rotation: Поворот, извлечённый из столбцов направления вперёд (`m02, m12, m22`) и вверх (`m01, m11, m21`).
# public Matrix4x4 transpose { get; }
transpose: Транспонированная матрица.
# public float determinant { get; }
determinant: Определитель матрицы.
# public Matrix4x4 inverse { get; }
inverse: Обратная матрица; нулевая матрица, если определитель почти нулевой (необратимая).
# public Vector4 GetColumn(int i)
GetColumn: Возвращает столбец `i` (`0..3`) как `Vector4`.
# public Vector4 GetRow(int i)
GetRow: Возвращает строку `i` (`0..3`) как `Vector4`.
# public void SetColumn(int i, Vector4 v)
SetColumn: Записывает `Vector4` в столбец `i`.
# public void SetRow(int i, Vector4 v)
SetRow: Записывает `Vector4` в строку `i`.
# public static Matrix4x4 TRS(Vector3 pos, Quaternion q, Vector3 s)
TRS: Создаёт матрицу «масштаб, затем поворот, затем перенос»: `T(pos) * R(q) * S(s)`.
# public void SetTRS(Vector3 pos, Quaternion q, Vector3 s)
SetTRS: Записывает в матрицу результат `TRS(pos, q, s)`.
# public static Matrix4x4 Translate(Vector3 v)
Translate: Матрица переноса на вектор `v`.
# public static Matrix4x4 Rotate(Quaternion q)
Rotate: Матрица поворота по кватерниону `q`.
# public static Matrix4x4 Scale(Vector3 v)
Scale: Матрица масштаба с коэффициентами `v` по осям.
# public static Matrix4x4 operator *(Matrix4x4 a, Matrix4x4 b)
# public static Vector4 operator *(Matrix4x4 m, Vector4 v)
operator Multiply: `Matrix4x4 * Matrix4x4` — композиция (в `a * b` правая матрица применяется первой); `Matrix4x4 * Vector4` — преобразование четырёхмерного вектора.
# public Vector3 MultiplyPoint3x4(Vector3 p)
MultiplyPoint3x4: Преобразует точку аффинной частью матрицы (учитывается перенос, нижняя строка игнорируется) — быстрый вариант для TRS-матриц.
# public Vector3 MultiplyPoint(Vector3 p)
MultiplyPoint: Преобразует точку полной матрицей с делением на `w` (подходит для проекционных матриц).
# public Vector3 MultiplyVector(Vector3 p)
MultiplyVector: Преобразует направление: поворот и масштаб без переноса.
# public void MultiplyPoints3x4(ReadOnlySpan<Vector3> source, Span<Vector3> destination)
MultiplyPoints3x4: Преобразует массив точек `source` в `destination` (как `MultiplyPoint3x4`); обрабатывается `min(source.Length, destination.Length)` элементов, `destination` может совпадать с `source`.
# public void MultiplyVectors(ReadOnlySpan<Vector3> source, Span<Vector3> destination)
MultiplyVectors: Преобразует массив направлений `source` в `destination` (как `MultiplyVector`); обрабатывается `min(source.Length, destination.Length)` элементов, буферы могут совпадать.
# public Vector3 GetPosition()
GetPosition: Позиция (перенос) из столбца `m03, m13, m23`.
# public static float Determinant(Matrix4x4 m)
Determinant: Определитель матрицы `m` (то же, что `m.determinant`).
# public bool ValidTRS()
ValidTRS: `true`, если матрица представима как перенос × поворот × масштаб (нижняя строка `0 0 0 1`, оси ортогональны, нет скоса и проекции).
# public static Matrix4x4 Perspective(float fov, float aspect, float zNear, float zFar)
Perspective: Перспективная проекция: `fov` — вертикальный угол обзора в градусах, `aspect` — ширина/высота, `zNear`/`zFar` — плоскости отсечения (OpenGL-соглашение).
# public static Matrix4x4 Ortho(float left, float right, float bottom, float top, float zNear, float zFar)
Ortho: Ортографическая проекция по границам `left`/`right`/`bottom`/`top` и плоскостям `zNear`/`zFar`.
# public static Matrix4x4 Frustum(float left, float right, float bottom, float top, float zNear, float zFar)
Frustum: Перспективная проекция по границам усечённой пирамиды на ближней плоскости (допускает асимметрию).
# public static Matrix4x4 LookAt(Vector3 from, Vector3 to, Vector3 up)
LookAt: Видовая матрица (мир в камеру) для камеры в точке `from`, направленной на `to` с вектором верха `up`; камера смотрит вдоль `−Z`.
# public static Matrix4x4 Inverse(Matrix4x4 m)
Inverse: Обратная матрица `m`; нулевая матрица, если она необратима (определитель почти нулевой).
# public bool Equals(Matrix4x4 o)
# public override bool Equals(object? obj)
Equals: Точное поэлементное сравнение с другой матрицей (или объектом).
# public override int GetHashCode()
GetHashCode: Хэш-код по диагонали и столбцу переноса.
# public static bool operator ==(Matrix4x4 a, Matrix4x4 b)
operator Equality: Точное поэлементное сравнение матриц.
# public static bool operator !=(Matrix4x4 a, Matrix4x4 b)
operator Inequality: `true`, если матрицы отличаются хотя бы в одном элементе.
# public override string ToString()
ToString: Многострочное представление: четыре строки по четыре элемента с пятью знаками после запятой.

@@ PrismEngine.Mathf
# static class Mathf
summary: Набор математических функций над `float`/`int`: тригонометрия, интерполяция, округление, ограничение значений, шум Перлина.
remarks: Тригонометрические функции работают в радианах; для перевода из градусов служат `Deg2Rad` и `Rad2Deg`, а функции с «углом» (`DeltaAngle`, `LerpAngle`, `MoveTowardsAngle`, `SmoothDampAngle`) принимают градусы. `Lerp`, `InverseLerp`, `SmoothStep` и `LerpAngle` зажимают `t`, у `LerpUnclamped` зажима нет. `Sign(0)` возвращает `1`, `Round` округляет к ближайшему чётному.
example: Интерполяция, ограничение и колебания
```csharp
using PrismEngine;

public class Pulse : MonoBehaviour
{
    public float minScale = 0.8f, maxScale = 1.2f, speed = 2f;
    float angle;
    float angleVelocity;
    public float targetAngle = 90f;

    void Update()
    {
        // 0..1..0 по времени, затем Lerp между границами масштаба.
        float t = Mathf.PingPong(Time.time * speed, 1f);
        float s = Mathf.Lerp(minScale, maxScale, Mathf.SmoothStep(0f, 1f, t));
        transform.localScale = new Vector3(s, s, s);

        // Плавный поворот в градусах по кратчайшему пути.
        angle = Mathf.SmoothDampAngle(angle, targetAngle, ref angleVelocity, 0.4f);
        transform.rotation = Quaternion.Euler(0f, angle, 0f);

        // Нормализованный прогресс и ограничение.
        float health = Mathf.Clamp(Input.GetAxis("Vertical") * 50f + 50f, 0f, 100f);
        float percent = Mathf.InverseLerp(0f, 100f, health);
        Debug.Log($"{Mathf.RoundToInt(percent * 100)}%  noise={Mathf.PerlinNoise(Time.time, 0f):0.00}");
    }
}
```
members:
# public const float PI = 3.1415927f
PI: Число π (3,14159…).
# public const float Deg2Rad = 0.017453292f
Deg2Rad: Коэффициент перевода градусов в радианы (`π / 180`).
# public const float Rad2Deg = 57.295776f
Rad2Deg: Коэффициент перевода радианов в градусы (`180 / π`).
# public const float Epsilon = 1E-45f
Epsilon: Наименьшее положительное значение `float` (денормализованное), используется как нижний порог в `Approximately`.
# public const float Infinity = Infinityf
Infinity: Положительная бесконечность `float`.
# public const float NegativeInfinity = -Infinityf
NegativeInfinity: Отрицательная бесконечность `float`.
# public static float Sin(float f)
Sin: Синус угла в радианах.
# public static float Cos(float f)
Cos: Косинус угла в радианах.
# public static float Tan(float f)
Tan: Тангенс угла в радианах.
# public static float Asin(float f)
Asin: Арксинус, результат в радианах (`NaN` вне `[-1, 1]`).
# public static float Acos(float f)
Acos: Арккосинус, результат в радианах (`NaN` вне `[-1, 1]`).
# public static float Atan(float f)
Atan: Арктангенс, результат в радианах.
# public static float Atan2(float y, float x)
Atan2: Угол в радианах между осью `X` и точкой `(x, y)`, в диапазоне `−π..π`.
# public static float Sqrt(float f)
Sqrt: Квадратный корень (`NaN` для отрицательных значений).
# public static float Abs(float f)
# public static int Abs(int v)
Abs: Модуль числа (перегрузки для `float` и `int`).
# public static float Pow(float f, float p)
Pow: Возведение `f` в степень `p`.
# public static float Exp(float p)
Exp: Экспонента `e^p`.
# public static float Log(float f)
# public static float Log(float f, float p)
Log: Логарифм: `Log(f)` — натуральный, `Log(f, p)` — по основанию `p`.
# public static float Floor(float f)
Floor: Наибольшее целое, не большее `f` (как `float`).
# public static float Ceil(float f)
Ceil: Наименьшее целое, не меньшее `f` (как `float`).
# public static float Round(float f)
Round: Округление к ближайшему целому; при равном расстоянии — к чётному (`0.5 → 0`, `1.5 → 2`).
# public static int FloorToInt(float f)
FloorToInt: Округление вниз до `int`.
# public static int CeilToInt(float f)
CeilToInt: Округление вверх до `int`.
# public static int RoundToInt(float f)
RoundToInt: Округление до ближайшего `int`; при равном расстоянии — к чётному.
# public static float Sign(float f)
Sign: Знак числа: `1` для `f >= 0` (включая `0`), `-1` для отрицательных (и `NaN`).
# public static float Min(float a, float b)
# public static int Min(int a, int b)
# public static float Min(params float[] values)
Min: Меньшее из значений: для двух `float`, двух `int` или произвольного списка `float`; для пустого списка возвращает `0`.
# public static float Max(float a, float b)
# public static int Max(int a, int b)
# public static float Max(params float[] values)
Max: Большее из значений: для двух `float`, двух `int` или произвольного списка `float`; для пустого списка возвращает `0`.
# public static float Clamp(float v, float min, float max)
# public static int Clamp(int v, int min, int max)
Clamp: Ограничивает значение диапазоном `[min, max]` (перегрузки для `float` и `int`); корректность `min <= max` не проверяется.
# public static float Clamp01(float v)
Clamp01: Ограничивает значение диапазоном `[0, 1]`.
# public static float Lerp(float a, float b, float t)
Lerp: Линейная интерполяция `a + (b - a) * t`; `t` зажимается в `[0, 1]`.
# public static float LerpUnclamped(float a, float b, float t)
LerpUnclamped: Линейная интерполяция без ограничения `t`.
# public static float InverseLerp(float a, float b, float v)
InverseLerp: Доля `v` между `a` и `b`, зажатая в `[0, 1]`; `0`, если `a == b`.
# public static float MoveTowards(float current, float target, float maxDelta)
MoveTowards: Сдвигает `current` к `target` не более чем на `maxDelta`, не перелетая; отрицательное `maxDelta` отдаляет от цели.
# public static float Repeat(float t, float length)
Repeat: Зацикливает `t` в диапазоне `[0, length)`.
# public static float PingPong(float t, float length)
PingPong: Значение, «качающееся» между `0` и `length` по мере роста `t`.
# public static float DeltaAngle(float current, float target)
DeltaAngle: Кратчайшая разность углов `target - current` в градусах, `(-180, 180]`.
# public static float LerpAngle(float a, float b, float t)
LerpAngle: Интерполяция углов в градусах по кратчайшему пути; `t` зажимается в `[0, 1]`.
# public static float SmoothStep(float from, float to, float t)
SmoothStep: Интерполяция от `from` к `to` по сглаженной кривой `3t² − 2t³` (плавный старт и финиш); `t` зажимается в `[0, 1]`.
# public static float Log10(float f)
Log10: Десятичный логарифм.
# public static bool IsPowerOfTwo(int value)
IsPowerOfTwo: `true`, если `value` — положительная степень двойки.
# public static int NextPowerOfTwo(int value)
NextPowerOfTwo: Наименьшая степень двойки, не меньшая `value` (`1` для `value <= 1`).
# public static int ClosestPowerOfTwo(int value)
ClosestPowerOfTwo: Ближайшая к `value` степень двойки (при равном расстоянии — меньшая).
# public static float MoveTowardsAngle(float current, float target, float maxDelta)
MoveTowardsAngle: Как `MoveTowards`, но для углов в градусах — идёт по кратчайшей дуге.
# public static float SmoothDamp(float current, float target, ref float currentVelocity, float smoothTime)
# public static float SmoothDamp(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed)
# public static float SmoothDamp(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
SmoothDamp: Плавно приближает `current` к `target` пружинным демпфированием; `currentVelocity` хранится между вызовами (обновляется методом), `smoothTime` — примерное время сближения в секундах (минимум `0.0001`), `maxSpeed` ограничивает скорость (по умолчанию без ограничения), `deltaTime` по умолчанию `Time.deltaTime`.
# public static float SmoothDampAngle(float current, float target, ref float currentVelocity, float smoothTime)
# public static float SmoothDampAngle(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed)
# public static float SmoothDampAngle(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
SmoothDampAngle: Как `SmoothDamp`, но для углов в градусах: идёт по кратчайшей дуге через переход `0°/360°`.
# public static float GammaToLinearSpace(float value)
GammaToLinearSpace: Переводит значение из гамма-пространства (sRGB) в линейное по точной кривой sRGB.
# public static float LinearToGammaSpace(float value)
LinearToGammaSpace: Переводит значение из линейного пространства в гамма-пространство (sRGB) по точной кривой.
# public static float PerlinNoise(float x, float y)
PerlinNoise: Двумерный шум Перлина (улучшенный, 2002), значения примерно в диапазоне `0..1`; повторяется с периодом 256 по каждой оси.
# public static float PerlinNoise1D(float x)
PerlinNoise1D: Одномерный шум Перлина: то же, что `PerlinNoise(x, 0.5f)`.
# public static bool Approximately(float a, float b)
Approximately: `true`, если `a` и `b` почти равны (относительная погрешность около `1e-6`).

@@ PrismEngine.Color
# struct Color
summary: Цвет RGBA с компонентами `float` (обычно `0..1`; значения вне диапазона допустимы для HDR и не зажимаются).
remarks: Для перевода между гамма- и линейным пространством служат свойства `linear` и `gamma`. `==` сравнивает компоненты строго, без допуска. Операторы `+ - * /` работают покомпонентно, включая альфу, без зажима. Для 8-битного представления используйте `Color32` (неявные преобразования в обе стороны), для четырёхмерного вектора — неявное преобразование `Vector4`.
example: Цвет по HSV и плавное затухание
```csharp
using PrismEngine;

public class ColorCycle : MonoBehaviour
{
    public float speed = 0.2f;
    MeshRenderer rend;

    void Start() => rend = GetComponent<MeshRenderer>();

    void Update()
    {
        // Оттенок бежит по кругу, насыщенность и яркость фиксированы.
        float hue = Mathf.Repeat(Time.time * speed, 1f);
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
# public static implicit operator Vector4(Color c)
# public static implicit operator Color(Vector4 v)
operator Implicit: Неявные преобразования `Color` ↔ `Vector4` (`r,g,b,a` ↔ `x,y,z,w`).
# public bool Equals(Color o)
# public override bool Equals(object? obj)
Equals: Строгое сравнение с другим `Color` (или объектом) по четырём компонентам.
# public override int GetHashCode()
GetHashCode: Хэш-код по четырём компонентам.
# public override string ToString()
ToString: Строка вида `RGBA(r, g, b, a)` с тремя знаками после запятой и инвариантной культурой.

@@ PrismEngine.Color32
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

@@ PrismEngine.Rect
# struct Rect
summary: Прямоугольник с осями, параллельными координатным: позиция (`x`, `y`) и размер (`width`, `height`); используется в Editor GUI и UI.
remarks: `x`/`y` — минимальный угол прямоугольника, `xMax = x + width`. `Contains` считает максимальные границы исключёнными, `Overlaps` не считает касание пересечением. Сеттеры `xMin`/`yMin`/`min` двигают только минимальную границу (меняя `width`/`height` так, чтобы максимум остался на месте), а `position` и `center` сдвигают прямоугольник целиком.
example: Проверка попадания и нормализованные координаты
```csharp
using PrismEngine;

public class RectDemo : MonoBehaviour
{
    void Start()
    {
        var area = new Rect(10f, 20f, 200f, 100f);        // x, y, ширина, высота
        var other = Rect.MinMaxRect(150f, 50f, 300f, 90f);

        Debug.Log(area.Contains(new Vector2(50f, 50f)));  // true
        Debug.Log(area.Overlaps(other));                  // true
        Debug.Log(area.center);                           // (110, 70)

        // Точка в центре прямоугольника и обратное преобразование.
        Vector2 p = Rect.NormalizedToPoint(area, new Vector2(0.5f, 0.5f));
        Vector2 n = Rect.PointToNormalized(area, p);
        Debug.Log($"{p} -> {n}");
    }
}
```
members:
# public Rect(float x, float y, float width, float height)
# public Rect(Vector2 position, Vector2 size)
# public Rect(Rect source)
.ctor: Создаёт прямоугольник: из `x`, `y`, `width`, `height`, из позиции и размера (`Vector2`) или копированием другого `Rect`.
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
# public Vector2 position { get; set; }
position: Позиция (`x`, `y`); при записи прямоугольник сдвигается целиком.
# public Vector2 size { get; set; }
size: Размер (`width`, `height`).
# public Vector2 center { get; set; }
center: Центр прямоугольника; при записи прямоугольник сдвигается с сохранением размера.
# public Vector2 min { get; set; }
min: Минимальный угол `(xMin, yMin)`; при записи максимальный угол остаётся на месте.
# public Vector2 max { get; set; }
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
# public bool Contains(Vector2 point)
# public bool Contains(Vector3 point)
Contains: `true`, если точка лежит внутри прямоугольника (минимальные границы включены, максимальные — нет); для `Vector3` `z` игнорируется.
# public bool Overlaps(Rect other)
Overlaps: `true`, если прямоугольники пересекаются (простое касание границ не считается).
# public static Vector2 NormalizedToPoint(Rect rectangle, Vector2 normalizedRectCoordinates)
NormalizedToPoint: Точка внутри `rectangle` по нормализованным координатам (`(0, 0)` — минимальный угол, `(1, 1)` — максимальный); координаты зажимаются в `[0, 1]`.
# public static Vector2 PointToNormalized(Rect rectangle, Vector2 point)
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

@@ PrismEngine.Bounds
# struct Bounds
summary: Ограничивающий объём, выровненный по осям (AABB): центр и размер; границы коллайдеров и рендереров.
remarks: Внутри хранятся центр и `extents` (половина размера); `size = extents * 2`. Операторы `==`/`!=` сравнивают с допуском (через `Vector3 ==`), а `Equals` — строго. `Intersects` и `Contains` считают границу включённой.
example: Объединение границ и проверка луча
```csharp
using PrismEngine;

public class BoundsDemo : MonoBehaviour
{
    void Start()
    {
        var box = new Bounds(Vector3.zero, new Vector3(2, 2, 2));   // центр, полный размер
        box.Encapsulate(new Vector3(5, 0, 0));                      // расширить до точки
        Debug.Log($"min={box.min} max={box.max} size={box.size}");

        var ray = new Ray(new Vector3(-10, 0, 0), Vector3.right);
        if (box.IntersectRay(ray, out float dist))
            Debug.Log($"луч входит на расстоянии {dist}");

        Vector3 nearest = box.ClosestPoint(new Vector3(0, 10, 0));
        Debug.Log($"ближайшая точка {nearest}, расстояние^2 = {box.SqrDistance(new Vector3(0, 10, 0))}");
    }
}
```
members:
# public Bounds(Vector3 center, Vector3 size)
.ctor: Создаёт объём по центру `center` и полному размеру `size`.
# public Vector3 center { get; set; }
center: Центр объёма.
# public Vector3 size { get; set; }
size: Полный размер по осям (`extents * 2`); при записи центр не меняется.
# public Vector3 extents { get; set; }
extents: Половина размера по осям; при записи центр не меняется.
# public Vector3 min { get; set; }
min: Минимальный угол `center - extents`; при записи максимальный угол остаётся на месте.
# public Vector3 max { get; set; }
max: Максимальный угол `center + extents`; при записи минимальный угол остаётся на месте.
# public void SetMinMax(Vector3 min, Vector3 max)
SetMinMax: Задаёт объём по минимальному и максимальному углам.
# public void Encapsulate(Vector3 point)
# public void Encapsulate(Bounds bounds)
Encapsulate: Расширяет объём так, чтобы он включал точку или другой `Bounds`.
# public void Expand(float amount)
# public void Expand(Vector3 amount)
Expand: Увеличивает `size` на `amount` по каждой оси (на одно число или `Vector3`); границы сдвигаются симметрично на `amount / 2`.
# public bool Intersects(Bounds bounds)
Intersects: `true`, если объёмы пересекаются (касание граней считается пересечением).
# public bool Contains(Vector3 point)
Contains: `true`, если точка внутри объёма или на его границе.
# public float SqrDistance(Vector3 point)
SqrDistance: Квадрат расстояния от точки до объёма (`0` для точки внутри).
# public Vector3 ClosestPoint(Vector3 point)
ClosestPoint: Ближайшая к точке точка объёма (сама точка, если она внутри).
# public bool IntersectRay(Ray ray, out float distance)
# public bool IntersectRay(Ray ray)
IntersectRay: `true`, если луч (вперёд от начала) пересекает объём; в `distance` — расстояние вдоль луча до первого касания (`0`, если начало луча внутри). Перегрузка без `out` только проверяет пересечение.
# public static bool operator ==(Bounds a, Bounds b)
operator Equality: Приблизительное равенство центров и `extents` (через `Vector3 ==`).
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

@@ PrismEngine.BoundsInt
# struct BoundsInt
summary: Целочисленный прямоугольный объём (позиция минимального угла и размер в клетках): диапазоны ячеек `Tilemap`, например `cellBounds`.
remarks: Максимум (`xMax`, `max`) исключается из объёма: допустимы ячейки `xMin <= x < xMax`. В отличие от `Bounds`, поля `x`/`y`/`z`, `min` и `max` доступны только для чтения — меняйте `position` и `size`.
members:
# public BoundsInt(Vector3Int position, Vector3Int size)
# public BoundsInt(int x, int y, int z, int sx, int sy, int sz)
.ctor: Создаёт объём по позиции минимального угла и размеру или по шести целым: `x, y, z, sx, sy, sz`.
# public Vector3Int position
position: Минимальный угол объёма (включительно).
# public Vector3Int size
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
# public Vector3Int min { get; }
min: Минимальный угол (то же, что `position`).
# public Vector3Int max { get; }
max: Максимальный угол, не входящий в объём: `position + size`.
# public IEnumerable<Vector3Int> allPositionsWithin { get; }
allPositionsWithin: Перечисляет все ячейки внутри объёма: `z` — внешний цикл, `x` меняется быстрее всего.
# public bool Contains(Vector3Int p)
Contains: `true`, если ячейка `p` лежит внутри объёма (минимум включён, максимум — нет).
# public override string ToString()
ToString: Строка вида `Position: (x, y, z), Size: (x, y, z)`.

@@ PrismEngine.Plane
# struct Plane
summary: Бесконечная плоскость, заданная нормалью и расстоянием: проверка стороны, проекция точки, пересечение с лучом.
remarks: Уравнение плоскости `dot(normal, p) + distance = 0`; `distance` — это минус смещение плоскости от начала координат вдоль нормали. Нормаль нормализуется конструкторами и методами `Set*`, но не при прямой записи в `normal`.
example: Точка под курсором на плоскости земли
```csharp
using PrismEngine;

public class GroundPicker : MonoBehaviour
{
    void Update()
    {
        var ground = new Plane(Vector3.up, Vector3.zero);          // нормаль и точка плоскости
        Ray ray = Camera.main.ScreenPointToRay(Input.mousePosition);
        if (ground.Raycast(ray, out float t))
        {
            Vector3 hit = ray.GetPoint(t);                         // точка на плоскости
            Debug.Log($"{hit}, над землёй: {ground.GetSide(transform.position)}");
        }
    }
}
```
members:
# public Plane(Vector3 inNormal, Vector3 inPoint)
# public Plane(Vector3 inNormal, float d)
# public Plane(Vector3 a, Vector3 b, Vector3 c)
.ctor: Создаёт плоскость: по нормали и точке плоскости, по нормали и расстоянию `d` (поле `distance`) или по трём точкам; нормаль нормализуется.
# public Vector3 normal { get; set; }
normal: Единичная нормаль плоскости.
# public float distance { get; set; }
distance: Расстояние в уравнении плоскости `dot(normal, p) + distance = 0` (минус смещение вдоль нормали от начала координат).
# public Plane flipped { get; }
flipped: Копия плоскости с обратной нормалью (та же плоскость, другая «лицевая» сторона).
# public void SetNormalAndPosition(Vector3 inNormal, Vector3 inPoint)
SetNormalAndPosition: Задаёт плоскость по нормали и точке на плоскости (нормаль нормализуется).
# public void Set3Points(Vector3 a, Vector3 b, Vector3 c)
Set3Points: Задаёт плоскость по трём точкам; нормаль — нормализованное `(b − a) × (c − a)`.
# public void Flip()
Flip: Меняет направление нормали на обратное на месте.
# public void Translate(Vector3 translation)
# public static Plane Translate(Plane plane, Vector3 translation)
Translate: Сдвигает плоскость на вектор: метод экземпляра изменяет плоскость, статический возвращает новую.
# public Vector3 ClosestPointOnPlane(Vector3 point)
ClosestPointOnPlane: Ближайшая к `point` точка на плоскости (проекция).
# public float GetDistanceToPoint(Vector3 point)
GetDistanceToPoint: Расстояние от `point` до плоскости со знаком: положительное со стороны нормали.
# public bool GetSide(Vector3 point)
GetSide: `true`, если точка лежит с той стороны, куда направлена нормаль (строго).
# public bool SameSide(Vector3 inPt0, Vector3 inPt1)
SameSide: `true`, если обе точки лежат по одну сторону плоскости.
# public bool Raycast(Ray ray, out float enter)
Raycast: Пересечение луча с плоскостью: `true` и расстояние вдоль луча в `enter`, если плоскость впереди; `false`, если луч параллелен плоскости или она позади (начало луча на плоскости тоже даёт `false`).
# public override string ToString()
# public string ToString(string? format)
# public string ToString(string? format, IFormatProvider? provider)
ToString: Строка вида `(normal:(..), distance:..)`; по умолчанию формат `0.##`, можно передать формат и провайдер.

@@ PrismEngine.Ray
# struct Ray
summary: Луч: начало `origin` и направление `direction`; используется в запросах `Physics`, `Camera.ScreenPointToRay`, `Plane.Raycast`, `Bounds.IntersectRay`.
remarks: Конструктор нормализует направление, но при прямой записи в поле `direction` нормализация не выполняется — точка `GetPoint(d)` тогда будет на расстоянии `d * |direction|`.
members:
# public Ray(Vector3 origin, Vector3 direction)
.ctor: Создаёт луч с началом `origin`; `direction` нормализуется.
# public Vector3 origin
origin: Начало луча в мировых координатах.
# public Vector3 direction
direction: Направление луча (единичный вектор, если задан через конструктор).
# public Vector3 GetPoint(float distance)
GetPoint: Точка на луче на расстоянии `distance` от начала: `origin + direction * distance`.

@@ PrismEngine.Pose
# struct Pose
summary: Поза в пространстве — позиция и поворот без масштаба.
members:
# public Pose(Vector3 position, Quaternion rotation)
.ctor: Создаёт позу из позиции и поворота.
# public Vector3 position
position: Позиция.
# public Quaternion rotation
rotation: Поворот.
# public static Pose identity { get; }
identity: Поза в начале координат без поворота.
# public Vector3 forward { get; }
forward: Направление «вперёд» позы: `rotation * Vector3.forward`.
# public Vector3 right { get; }
right: Направление «вправо» позы: `rotation * Vector3.right`.
# public Vector3 up { get; }
up: Направление «вверх» позы: `rotation * Vector3.up`.
# public Pose GetTransformedBy(Pose lhs)
GetTransformedBy: Выражает позу в системе координат `lhs`: позиция `lhs.position + lhs.rotation * position`, поворот `lhs.rotation * rotation`.
# public override string ToString()
ToString: Строка вида `(position, rotation)`.

@@ PrismEngine.LayerMask
# struct LayerMask
summary: Битовая маска слоёв (бит `i` — слой `i`) для запросов физики и камер.
remarks: Неявно преобразуется в `int` и из `int`, поэтому передаётся в `Physics.Raycast` и подобные методы. Имена слоёв задаются в Project Settings → Layers; поиск по имени чувствителен к регистру.
example: Маска слоёв для луча
```csharp
using PrismEngine;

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

@@ PrismEngine.Random
# static class Random
summary: Генератор псевдослучайных чисел: числа, точки на окружности и сфере, повороты и цвета.
remarks: Использует один общий генератор; `InitState` делает последовательность воспроизводимой. `Random.Range(float, float)` возвращает значение от `min` до `max` (максимум практически не достигается), в `Range(int, int)` максимум исключён; при `min > max` для целых генерируется исключение.
example: Случайное размещение и цвет
```csharp
using PrismEngine;

public class Scatter : MonoBehaviour
{
    public GameObject prefab;
    public int count = 10;

    void Start()
    {
        Random.InitState(42);                               // воспроизводимая раскладка
        for (int i = 0; i < count; i++)
        {
            Vector2 p = Random.insideUnitCircle * 5f;        // точка в круге радиуса 5
            var pos = new Vector3(p.x, 0f, p.y);
            var go = Instantiate(prefab, pos, Quaternion.Euler(0f, Random.Range(0f, 360f), 0f));
            var r = go.GetComponent<MeshRenderer>();
            if (r != null) r.color = Random.ColorHSV(0f, 1f, 0.6f, 1f, 0.8f, 1f);
        }
        bool coin = Random.value < 0.5f;
        int dice = Random.Range(1, 7);                      // 1..6
        Debug.Log($"{coin} {dice}");
    }
}
```
members:
# public static float value { get; }
value: Случайное число от `0` до `1` (единица практически не достигается).
# public static Vector3 insideUnitSphere { get; }
insideUnitSphere: Случайная точка внутри единичной сферы (равномерно по объёму).
# public static Vector3 onUnitSphere { get; }
onUnitSphere: Случайная точка на поверхности единичной сферы.
# public static Vector2 insideUnitCircle { get; }
insideUnitCircle: Случайная точка внутри единичного круга.
# public static Vector2 onUnitCircle { get; }
onUnitCircle: Случайная точка на единичной окружности.
# public static Quaternion rotationUniform { get; }
rotationUniform: Равномерно распределённый случайный поворот (метод Шумейкера).
# public static Quaternion rotation { get; }
rotation: Случайный поворот (то же, что `rotationUniform`).
# public static void InitState(int seed)
InitState: Инициализирует генератор начальным значением `seed`: одинаковый `seed` даёт одинаковую последовательность.
# public static float Range(float min, float max)
# public static int Range(int minInclusive, int maxExclusive)
Range: Случайное число: `Range(float, float)` — от `min` до `max` (максимум практически не достигается), `Range(int, int)` — целое от `minInclusive` (включительно) до `maxExclusive` (исключительно).
# public static Color ColorHSV()
# public static Color ColorHSV(float hueMin, float hueMax)
# public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax)
# public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax)
# public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax, float alphaMin, float alphaMax)
ColorHSV: Случайный цвет по диапазонам оттенка, насыщенности, яркости и альфы (каждая `0..1`); пропущенные диапазоны — полный диапазон для оттенка/насыщенности/яркости и альфа `1`.
