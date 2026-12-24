using ZEngine;
using ZEngine.UIElements;

public class LandingRound : MonoBehaviour
{
    public Transform pad = null!;
    public float speed = 4f;
    public float tolerance = 0.6f;

    enum Phase { Ready, Moving, Finished }
    Phase phase;
    float3 start;
    Label hint = null!;

    void Start()
    {
        start = transform.position;
        var root = GetComponent<UIDocument>()!.rootVisualElement!;
        // The panel replaces root inline styles when the logical size changes.
        var hud = new VisualElement();
        hud.style.flexGrow = 1f;
        hud.style.Set("align-items", "center");
        root.Add(hud);
        hint = new Label();
        hint.style.Set("margin-top", "60px");
        hint.style.Set("padding", "18px");
        hint.style.Set("border-radius", "14px");
        hint.style.Set("font-size", "36px");
        hint.style.Set("color", "#ffffff");
        hud.Add(hint);
        ResetRound();
    }

    void ResetRound()
    {
        transform.position = start;
        phase = Phase.Ready;
        hint.style.Set("background-color", "#152638");
        hint.text = "Удерживай D и отпусти над площадкой";
    }

    void Update()
    {
        if (Input.GetKeyDown(KeyCode.R))
        {
            ResetRound();
            return;
        }
        if (phase == Phase.Ready && Input.GetKeyDown(KeyCode.D))
            phase = Phase.Moving;
        if (phase != Phase.Moving) return;

        var p = transform.position;
        if (Input.GetKey(KeyCode.D) && p.x < pad.position.x + tolerance + 1f)
        {
            p.x += speed * Time.deltaTime;
            transform.position = p;
            return;
        }

        phase = Phase.Finished;
        bool hit = math.abs(p.x - pad.position.x) <= tolerance;
        hint.style.Set("background-color", hit ? "#05634c" : "#8a3225");
        hint.text = hit ? "Точно!   R — ещё раз" : "Мимо!   R — ещё раз";
    }
}
