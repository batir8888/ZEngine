// UI smoke test: layout math, text, headless rendering of a canvas and pointer interaction.
#include "TestCompat.h"

#include <cstdio>

#include "prism/Components.h"
#include "prism/Font.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"
#include "prism/UI.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 0.01f) { return std::fabs(a - b) < eps; }

static GameObject* MakeCanvas(Scene& s, const char* name = "Canvas") {
    GameObject* c = s.Create(name);
    c->AddComponent("Canvas");
    return c;
}

static GameObject* MakeElement(Scene& s, GameObject* parent, const char* name, Vec2 anchoredPos, Vec2 size) {
    GameObject* g = s.Create(name, parent->transform);
    auto* rt = static_cast<RectTransform*>(g->AddComponent("RectTransform"));
    rt->anchoredPosition = anchoredPos;
    rt->sizeDelta = size;
    return g;
}

static void TestLayout() {
    Scene scene;
    GameObject* canvas = MakeCanvas(scene);
    UISystem ui;
    UIDrawData data;

    // Centered 200x100 element on an 800x600 canvas: screen rect x 300..500, y 250..350.
    GameObject* a = MakeElement(scene, canvas, "A", {0, 0}, {200, 100});
    ui.Build(scene, 800, 600, data);
    Vec2 mn, mx;
    CHECK(ui.ScreenRect(a->id, mn, mx));
    CHECK(Near(mn.x, 300) && Near(mx.x, 500) && Near(mn.y, 250) && Near(mx.y, 350));

    // Anchored to the top-left corner with the pivot in the corner.
    GameObject* b = MakeElement(scene, canvas, "B", {10, -10}, {50, 20});
    auto* rb = b->GetComponent<RectTransform>();
    rb->anchorMin = rb->anchorMax = {0, 1};
    rb->pivot = {0, 1};
    ui.Build(scene, 800, 600, data);
    CHECK(ui.ScreenRect(b->id, mn, mx));
    CHECK(Near(mn.x, 10) && Near(mn.y, 10) && Near(mx.x, 60) && Near(mx.y, 30));

    // Stretch with a 20 px margin on every side.
    GameObject* c = MakeElement(scene, canvas, "C", {0, 0}, {-40, -40});
    auto* rc = c->GetComponent<RectTransform>();
    rc->anchorMin = {0, 0};
    rc->anchorMax = {1, 1};
    ui.Build(scene, 800, 600, data);
    CHECK(ui.ScreenRect(c->id, mn, mx));
    CHECK(Near(mn.x, 20) && Near(mn.y, 20) && Near(mx.x, 780) && Near(mx.y, 580));

    // Children are positioned relative to the parent rectangle.
    GameObject* d = MakeElement(scene, c, "D", {0, 0}, {100, 100});
    ui.Build(scene, 800, 600, data);
    CHECK(ui.ScreenRect(d->id, mn, mx));
    CHECK(Near(mn.x, 350) && Near(mx.x, 450));

    // Scale with screen size: 1000x500 reference on a 2000x1000 target doubles everything.
    auto* cv = canvas->GetComponent<Canvas>();
    cv->scaleMode = (int)CanvasScaleMode::ScaleWithScreenSize;
    cv->referenceResolution = {1000, 500};
    ui.Build(scene, 2000, 1000, data);
    CHECK(Near(ui.PixelsPerUnit(a->id), 2.0f));
    CHECK(ui.ScreenRect(a->id, mn, mx));
    CHECK(Near(mx.x - mn.x, 400) && Near(mx.y - mn.y, 200));

    // Rotation about the pivot keeps the centre and swaps the extents of a 90 degree turn.
    cv->scaleMode = (int)CanvasScaleMode::ConstantPixelSize;
    a->GetComponent<RectTransform>()->rotation = 90;
    ui.Build(scene, 800, 600, data);
    CHECK(ui.ScreenRect(a->id, mn, mx));
    CHECK(Near(mx.x - mn.x, 100) && Near(mx.y - mn.y, 200));
    CHECK(Near((mn.x + mx.x) / 2, 400) && Near((mn.y + mx.y) / 2, 300));
}

static void TestInteraction() {
    Scene scene;
    GameObject* canvas = MakeCanvas(scene);
    UISystem ui;
    UIDrawData data;

    GameObject* btnGo = MakeElement(scene, canvas, "Button", {-200, 0}, {160, 60});
    btnGo->AddComponent("UIImage");
    auto* btn = static_cast<UIButton*>(btnGo->AddComponent("UIButton"));

    GameObject* togGo = MakeElement(scene, canvas, "Toggle", {0, 0}, {40, 40});
    auto* tog = static_cast<UIToggle*>(togGo->AddComponent("UIToggle"));
    tog->isOn = false;

    GameObject* slGo = MakeElement(scene, canvas, "Slider", {0, -150}, {300, 30});
    auto* sl = static_cast<UISlider*>(slGo->AddComponent("UISlider"));
    sl->value = 0;

    // A text label on top of the button must not steal the click (not a raycast target).
    GameObject* lbl = MakeElement(scene, btnGo, "Label", {0, 0}, {160, 60});
    lbl->AddComponent("UIText");

    ui.Build(scene, 800, 600, data);
    Vec2 mn, mx;
    CHECK(ui.ScreenRect(btnGo->id, mn, mx));
    Vec2 bc{(mn.x + mx.x) / 2, (mn.y + mx.y) / 2};

    // Hover.
    ui.Update(scene, bc, false, true);
    CHECK(ui.PointerOverUI());
    CHECK(ui.Hovered() == btnGo->id);
    ui.Update(scene, {5, 5}, false, true);
    CHECK(!ui.PointerOverUI());

    // Press + release over the button = click.
    ui.Update(scene, bc, true, true);
    CHECK(ui.Pressed() == btnGo->id);
    CHECK(ui.TakeEvents().empty());
    ui.Update(scene, bc, false, true);
    auto ev = ui.TakeEvents();
    CHECK(ev.size() == 1 && ev[0].kind == UIEventKind::Click && ev[0].component == btn->id);

    // Press on the button, release elsewhere: no click.
    ui.Update(scene, bc, true, true);
    ui.Update(scene, {5, 5}, false, true);
    CHECK(ui.TakeEvents().empty());

    // Non-interactable buttons do nothing.
    btn->interactable = false;
    ui.Update(scene, bc, true, true);
    ui.Update(scene, bc, false, true);
    CHECK(ui.TakeEvents().empty());
    btn->interactable = true;

    // Toggle.
    CHECK(ui.ScreenRect(togGo->id, mn, mx));
    Vec2 tc{(mn.x + mx.x) / 2, (mn.y + mx.y) / 2};
    ui.Update(scene, tc, true, true);
    ui.Update(scene, tc, false, true);
    ev = ui.TakeEvents();
    CHECK(ev.size() == 1 && ev[0].kind == UIEventKind::ValueChanged && ev[0].value == 1.0f);
    CHECK(tog->isOn);

    // Slider: dragging to the right end sets the maximum, to the left end the minimum.
    CHECK(ui.ScreenRect(slGo->id, mn, mx));
    float cy = (mn.y + mx.y) / 2;
    ui.Update(scene, {mn.x + (mx.x - mn.x) * 0.5f, cy}, true, true);
    CHECK(sl->value > 0.4f && sl->value < 0.6f);
    ui.Update(scene, {mx.x + 50, cy}, true, true);    // still dragging outside the rect
    CHECK(Near(sl->value, 1.0f));
    ui.Update(scene, {mx.x + 50, cy}, false, true);
    CHECK(!ui.TakeEvents().empty());

    // Input disabled (e.g. game view not focused).
    ui.Update(scene, bc, true, false);
    CHECK(!ui.PointerOverUI());
}

static void TestRender(const fs::path& exeDir) {
    FontLibrary::Get().SetDefaultFont(exeDir / "fonts" / "DefaultFont.ttf");
    CHECK(FontLibrary::Get().HasDefaultFont());
    auto atlas = FontLibrary::Get().Atlas("", 32);
    CHECK(atlas != nullptr);
    if (atlas) {
        CHECK(atlas->Glyph('A') != nullptr);
        CHECK(atlas->Glyph(0x416) != nullptr);          // Cyrillic Zhe
        CHECK(atlas->Glyph('A')->advance > 5.0f);
        CHECK(atlas->lineHeight > 20.0f);
    }

    Scene scene;
    GameObject* canvas = MakeCanvas(scene);
    GameObject* red = MakeElement(scene, canvas, "Red", {0, 0}, {100, 60});
    auto* img = static_cast<UIImage*>(red->AddComponent("UIImage"));
    img->color = {1, 0, 0, 1};
    GameObject* text = MakeElement(scene, canvas, "Text", {0, -70}, {300, 50});
    auto* tx = static_cast<UIText*>(text->AddComponent("UIText"));
    tx->text = "Hello Привет";
    tx->fontSize = 32;
    tx->alignment = (int)TextAlign::MiddleCenter;
    tx->color = {1, 1, 1, 1};

    Renderer r;
    if (!r.Init(nullptr, 0, 0)) {
        std::printf("renderer unavailable, skipping render checks\n");
        return;
    }
    auto rt = r.CreateRenderTarget(320, 200);
    ViewParams vp;
    vp.view = Mat4::LookAtLH({0, 0, -5}, {0, 0, 0}, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, 1.6f, 0.1f, 50.0f);
    vp.cameraPos = {0, 0, -5};
    vp.clearColor = {0, 0, 0, 1};
    vp.useSkybox = false;
    vp.drawDebugLines = false;
    r.RenderScene(scene, vp, *rt);

    UISystem ui;
    UIDrawData data;
    ui.Build(scene, 320, 200, data);
    CHECK(!data.vertices.empty());
    CHECK(data.batches.size() >= 2);   // solid quad + glyph atlas
    r.DrawUI(data, *rt);

    std::vector<uint8_t> px;
    CHECK(r.ReadbackRGBA(*rt, px));
    auto at = [&](int x, int y, int c) { return (int)px[((size_t)y * 320 + x) * 4 + c]; };
    // The red rectangle is centred at (160,100), 100x60 px.
    CHECK(at(160, 100, 0) > 240 && at(160, 100, 1) < 15 && at(160, 100, 2) < 15);
    CHECK(at(105, 100, 0) < 15);   // left of it: untouched background
    // Text sits below (centre y = 100 + 70 = 170): white pixels exist in that band.
    int bright = 0;
    for (int y = 150; y < 190; ++y)
        for (int x = 40; x < 280; ++x)
            if (at(x, y, 0) > 200 && at(x, y, 1) > 200 && at(x, y, 2) > 200) ++bright;
    std::printf("text pixels: %d\n", bright);
    CHECK(bright > 150);
    r.Shutdown();
}

int main() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    fs::path exeDir = fs::path(buf).parent_path();
    RegisterBuiltinComponents();
    TestLayout();
    TestInteraction();
    TestRender(exeDir);
    if (g_failures == 0) std::printf("ui smoke test: OK\n");
    else std::printf("ui smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
