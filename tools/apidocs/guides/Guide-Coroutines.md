# Корутины и Invoke

**Корутина** — метод-итератор (`IEnumerator`), выполнение которого растягивается на несколько кадров.
Корутину запускает [[MonoBehaviour]] методом `StartCoroutine`; она принадлежит этому скрипту, и все его корутины
можно остановить одним вызовом.

```csharp
using System.Collections;
using PrismEngine;

public class Blink : MonoBehaviour
{
    public float interval = 0.2f;

    void Start() => StartCoroutine(Run());

    IEnumerator Run()
    {
        var r = GetComponent<MeshRenderer>();
        while (true)
        {
            r.color = Color.red;
            yield return new WaitForSeconds(interval);
            r.color = Color.white;
            yield return new WaitForSeconds(interval);
        }
    }
}
```

## Что можно вернуть через `yield return`

| Значение | Когда продолжится корутина |
|---|---|
| `null` | В следующем кадре |
| [[WaitForSeconds]]`(t)` | Через `t` секунд игрового времени |
| [[WaitForFixedUpdate]] | В следующем кадре (сейчас ведёт себя как `yield return null`) |
| [[WaitForEndOfFrame]] | В следующем кадре (сейчас ведёт себя как `yield return null`) |
| [[WaitUntil]]`(() => условие)` | Когда условие станет `true` |
| [[WaitWhile]]`(() => условие)` | Пока условие `true` |
| [[Coroutine]] | Когда вложенная корутина завершится (`yield return StartCoroutine(...)`) |
| [[AsyncOperation]] | Когда операция завершится (`isDone`) |
| `WebRequest.SendWebRequest()` | Когда запрос завершится — см. [[Networking-WebRequest]] |

```csharp
using System.Collections;
using PrismEngine;

public class Sequence : MonoBehaviour
{
    public Transform door;
    bool opened;

    IEnumerator Start()                       // Start сам может быть корутиной
    {
        yield return new WaitUntil(() => opened);
        yield return StartCoroutine(Slide(door, Vector3.up * 3f, 1.5f));
        Debug.Log("дверь открыта");
    }

    IEnumerator Slide(Transform t, Vector3 delta, float seconds)
    {
        Vector3 from = t.position, to = from + delta;
        for (float e = 0; e < seconds; e += Time.deltaTime)
        {
            t.position = Vector3.Lerp(from, to, e / seconds);
            yield return null;
        }
        t.position = to;
    }

    public void Open() => opened = true;
}
```

## Управление

| Метод | Назначение |
|---|---|
| `StartCoroutine(IEnumerator)` | Запускает корутину, возвращает `Coroutine` |
| `StopCoroutine(Coroutine)` | Останавливает конкретную корутину |
| `StopAllCoroutines()` | Останавливает все корутины этого скрипта |

> **Не кэшируйте `WaitForSeconds`.** Счётчик времени хранится в самом объекте: повторное использование экземпляра
> приводит к мгновенному продолжению. Создавайте `new WaitForSeconds(t)` при каждом `yield return`.

> **Ограничения.** Шаги корутин выполняются внутри сообщения `Update` скрипта; `StopCoroutine` принимает только
> объект `Coroutine` (перегрузок со строкой и `IEnumerator` нет). Основной инструмент растянутой во времени логики — корутины (возврата `async`-кода в главный
> поток игры нет); `WebRequest` поддерживает и `yield return`, и `await`. Корутины теряются при перезагрузке
> кода во время Play.

## Invoke

Отложенные вызовы метода по имени (метод без параметров, любой видимости):

```csharp
using PrismEngine;

public class Timer : MonoBehaviour
{
    void Start()
    {
        Invoke(nameof(Ping), 2f);                  // один раз через 2 с
        InvokeRepeating(nameof(Tick), 1f, 0.5f);   // через 1 с, затем каждые 0.5 с
    }

    void Ping() => Debug.Log("ping");
    void Tick()
    {
        Debug.Log("tick");
        if (Time.time > 10f) CancelInvoke(nameof(Tick));
    }
}
```

`CancelInvoke()` отменяет все, `CancelInvoke(name)` — один; `IsInvoking(name)` проверяет, ожидает ли вызов.
