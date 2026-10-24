# Ввод

В движке две системы ввода, они работают одновременно:

| Система | Когда использовать |
|---|---|
| Классический [[Input]] | Быстрые прототипы: опрос клавиш, мыши, осей `Horizontal`/`Vertical` |
| [[ZEngine.InputSystem\|Input System]] | Ассет `.inputactions`: карты, действия, схемы управления, перепривязка клавиш |

## Классический Input

```csharp
using ZEngine;

public class Player : MonoBehaviour
{
    public float speed = 4f;

    void Update()
    {
        float h = Input.GetAxis("Horizontal");
        float v = Input.GetAxis("Vertical");
        transform.Translate(new float3(h, 0, v) * (speed * Time.deltaTime));

        if (Input.GetKeyDown(KeyCode.Space)) Debug.Log("прыжок");
        if (Input.GetMouseButton(0)) Debug.Log($"мышь: {Input.mousePosition}");

        Cursor.lockState = Input.GetKey(KeyCode.LeftAlt) ? CursorLockMode.None : CursorLockMode.Locked;
        if (Gamepad.isConnected) Debug.Log(Gamepad.leftStick);
    }
}
```

> **Оси.** `Input.GetAxis` знает оси `Horizontal`, `Vertical`, `Mouse X`, `Mouse Y`, `Mouse ScrollWheel`,
> `Look X/Y`, `Jump`, `Fire1`; любое другое имя возвращает `0`. Сглаживание есть только у `Horizontal` и `Vertical`.
> В редакторе ввод работает, пока Game view в фокусе и Play не на паузе. Левая и правая клавиши `Shift` / `Ctrl` /
> `Alt` имеют один код `KeyCode` и неразличимы.

### Касания и перо

`Input.touchCount`, `Input.GetTouch(i)` / `Input.touches` — пальцы на сенсорном экране: `fingerId`,
`position` и `deltaPosition` в пикселях от левого нижнего угла, `phase`
(`Began`/`Moved`/`Stationary`/`Ended`/`Canceled`), `pressure`, `radius`, `tapCount`.

`Pen.current` (`null`, если перо не рядом с экраном): `tip`, `pressure`, `tilt`, `twist`, `eraser`,
`barrelButton`, `tipPressedThisFrame`. Касания и перо также приходят как мышь.

## Input System (`ZEngine.InputSystem`)

Ассет `.inputactions` (Project → Create → Input Actions) редактируется в Inspector: карты, действия, привязки,
композиты, схемы управления.

```csharp
using ZEngine;
using ZEngine.InputSystem;

public class Hero : MonoBehaviour
{
    InputActionAsset input = null!;
    InputAction move = null!, jump = null!;

    void Awake()
    {
        input = InputActionAsset.Load("Assets/Input/Player.inputactions");
        move = input.FindAction("Player/Move");          // "Карта/Действие" или просто имя
        jump = input["Jump"];
        jump.performed += ctx => Debug.Log("jump");
        input.Enable();
    }

    void Update()
    {
        float2 m = move.ReadValue<float2>();
        transform.Translate(new float3(m.x, 0, m.y) * Time.deltaTime);
        if (jump.WasPressedThisFrame()) Debug.Log("нажат прыжок");
    }

    // Перепривязка в игре; переопределения сохраняются в JSON.
    void Rebind() => jump.PerformInteractiveRebinding(0)
        .OnComplete(_ => PlayerPrefs.SetString("binds", input.SaveBindingOverridesAsJson())).Start();
}
```

| Элемент | Примеры |
|---|---|
| Пути контролов | `<Keyboard>/space`, `<Mouse>/leftButton`, `<Mouse>/delta`, `<Gamepad>/leftStick`, `<Gamepad>/buttonSouth`, `<Touchscreen>/primaryTouch/position`, `<Pen>/pressure` |
| Композиты | `2DVector` (up/down/left/right), `1DAxis` (negative/positive), `ButtonWithOneModifier` |
| Процессоры | `invert`, `scale(factor=2)`, `normalize`, `clamp(min,max)`, `axisDeadzone`, `stickDeadzone` |
| Взаимодействия | `hold(duration=0.5)`, `press`, `tap` |

`input.bindingMask = "Gamepad"` оставляет привязки только одной схемы управления.

> **Действия из кода.** У `InputAction`, созданного в коде, `expectedControlType` по умолчанию `"Button"`: чтобы
> `ReadValue<float2>()` вернул обе компоненты, задайте `"Vector2"` (имя типа значения, как в Unity). Действия из ассета `.inputactions` берут тип из ассета.

Основные типы: [[InputSystem-InputActionAsset|InputActionAsset]], [[InputSystem-InputActionMap|InputActionMap]],
[[InputSystem-InputAction|InputAction]], [[InputSystem-InputBinding|InputBinding]],
[[InputSystem-RebindingOperation|RebindingOperation]].
