#include "prism/UI.h"

namespace prism {

// ============================== components ==================================
void Canvas::Describe(IArchive& ar) {
    static const char* kModes[] = {"ConstantPixelSize", "ScaleWithScreenSize"};
    ar.Int(P("sortOrder"), sortOrder);
    ar.Choice(P("scaleMode"), scaleMode, kModes, 2);
    ar.Float(PRange("scaleFactor", 0.1f, 8.0f), scaleFactor);
    ar.Vector2(P("referenceResolution"), referenceResolution);
    ar.Float(PRange("match", 0, 1), match);
}

void RectTransform::Describe(IArchive& ar) {
    ar.Vector2(P("anchorMin"), anchorMin);
    ar.Vector2(P("anchorMax"), anchorMax);
    ar.Vector2(P("pivot"), pivot);
    ar.Vector2(P("anchoredPosition"), anchoredPosition);
    ar.Vector2(P("sizeDelta"), sizeDelta);
    ar.Float(P("rotation"), rotation);
    ar.Vector2(P("scale"), scale);
}

void UIImage::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("sprite", "Texture"), sprite);
    ar.Colour(P("color"), color);
    ar.Bool(P("raycastTarget"), raycastTarget);
    ar.Float(PRange("fillAmount", 0, 1), fillAmount);
}

void UIText::Describe(IArchive& ar) {
    static const char* kAlign[] = {"UpperLeft", "UpperCenter", "UpperRight", "MiddleLeft", "MiddleCenter",
                                   "MiddleRight", "LowerLeft", "LowerCenter", "LowerRight"};
    ar.Text(P("text"), text);
    ar.AssetRef(PAsset("font", "Font"), font);
    ar.Float(P("fontSize"), fontSize);
    ar.Colour(P("color"), color);
    ar.Choice(P("alignment"), alignment, kAlign, 9);
    ar.Bool(P("wrap"), wrap);
    ar.Bool(P("raycastTarget"), raycastTarget);
}

void UIButton::Describe(IArchive& ar) {
    ar.Bool(P("interactable"), interactable);
    ar.Colour(P("normalColor"), normalColor);
    ar.Colour(P("hoverColor"), hoverColor);
    ar.Colour(P("pressedColor"), pressedColor);
    ar.Colour(P("disabledColor"), disabledColor);
}

void UIToggle::Describe(IArchive& ar) {
    ar.Bool(P("isOn"), isOn);
    ar.Bool(P("interactable"), interactable);
    ar.Colour(P("backgroundColor"), backgroundColor);
    ar.Colour(P("checkColor"), checkColor);
}

void UISlider::Describe(IArchive& ar) {
    ar.Float(P("value"), value);
    ar.Float(P("minValue"), minValue);
    ar.Float(P("maxValue"), maxValue);
    ar.Bool(P("wholeNumbers"), wholeNumbers);
    ar.Bool(P("interactable"), interactable);
    ar.Colour(P("backgroundColor"), backgroundColor);
    ar.Colour(P("fillColor"), fillColor);
    ar.Colour(P("handleColor"), handleColor);
}

// ================================ geometry ==================================
UISystem::Affine UISystem::Affine::Then(const Affine& o) const {
    Affine r;
    r.a = o.a * a + o.c * b;
    r.b = o.b * a + o.d * b;
    r.c = o.a * c + o.c * d;
    r.d = o.b * c + o.d * d;
    r.tx = o.a * tx + o.c * ty + o.tx;
    r.ty = o.b * tx + o.d * ty + o.ty;
    return r;
}

bool UISystem::Affine::Invert(Affine& out) const {
    float det = a * d - b * c;
    if (std::fabs(det) < 1e-12f) return false;
    float id = 1.0f / det;
    out.a = d * id;
    out.b = -b * id;
    out.c = -c * id;
    out.d = a * id;
    out.tx = -(out.a * tx + out.c * ty);
    out.ty = -(out.b * tx + out.d * ty);
    return true;
}

namespace {

Vec2 Mul(Vec2 a, Vec2 b) { return {a.x * b.x, a.y * b.y}; }

float ToLinear(float c) { return std::pow(std::max(c, 0.0f), 2.2f); }

void AddQuad(UIDrawData& out, Texture* tex, const Vec2 p[4], float u0, float v0, float u1, float v1, const Color& c) {
    // p: top-left, top-right, bottom-right, bottom-left (pixels).
    float r = ToLinear(c.r), g = ToLinear(c.g), b = ToLinear(c.b), a = c.a;
    auto v = [&](Vec2 pos, float u, float vv) { return UIVertex{pos.x, pos.y, u, vv, r, g, b, a}; };
    UIVertex q[4] = {v(p[0], u0, v0), v(p[1], u1, v0), v(p[2], u1, v1), v(p[3], u0, v1)};
    uint32_t first = (uint32_t)out.vertices.size();
    for (int i : {0, 1, 2, 0, 2, 3}) out.vertices.push_back(q[i]);
    if (!out.batches.empty() && out.batches.back().texture == tex) {
        out.batches.back().count += 6;
    } else {
        out.batches.push_back({tex, first, 6});
    }
}

}  // namespace

// ================================ layout ====================================
void UISystem::LayoutChildren(Transform& parent, Vec2 pmin, Vec2 psize, const Affine& pworld, float scale, ObjectId canvas, int height) {
    for (Transform* child : parent.Children()) {
        GameObject* go = child->gameObject;
        auto* rt = go->GetComponent<RectTransform>();
        if (!rt) continue;
        Vec2 amin = pmin + Mul(rt->anchorMin, psize);
        Vec2 amax = pmin + Mul(rt->anchorMax, psize);
        Vec2 size = (amax - amin) + rt->sizeDelta;
        Vec2 ref = amin + Mul(amax - amin, rt->pivot);
        Vec2 pivotPos = ref + rt->anchoredPosition;
        Vec2 min = pivotPos - Mul(rt->pivot, size);

        // Rotation / scale about the pivot.
        float rad = rt->rotation * kDeg2Rad, cs = std::cos(rad), sn = std::sin(rad);
        Affine local;
        local.a = cs * rt->scale.x;
        local.b = sn * rt->scale.x;
        local.c = -sn * rt->scale.y;
        local.d = cs * rt->scale.y;
        local.tx = pivotPos.x - (local.a * pivotPos.x + local.c * pivotPos.y);
        local.ty = pivotPos.y - (local.b * pivotPos.x + local.d * pivotPos.y);
        Affine world = local.Then(pworld);

        Node& n = nodes_[go->id];
        n.min = min;
        n.size = size;
        n.world = world;
        n.parentSize = psize;
        n.scale = scale;
        n.canvas = canvas;
        n.height = height;
        if (go->ActiveSelf()) {
            if (go->ActiveInHierarchy()) drawOrder_.push_back(go->id);
            LayoutChildren(*child, min, size, world, scale, canvas, height);
        }
    }
}

void UISystem::LayoutCanvas(Scene&, GameObject& cgo, int width, int height) {
    auto* cv = cgo.GetComponent<Canvas>();
    float scale = 1.0f;
    if (cv->scaleMode == (int)CanvasScaleMode::ConstantPixelSize) {
        scale = std::max(0.01f, cv->scaleFactor);
    } else {
        float lw = std::log2((float)width / std::max(1.0f, cv->referenceResolution.x));
        float lh = std::log2((float)height / std::max(1.0f, cv->referenceResolution.y));
        scale = std::exp2(Lerp(lw, lh, Clamp(cv->match, 0, 1)));
    }
    Vec2 size{(float)width / scale, (float)height / scale};
    Node& n = nodes_[cgo.id];
    n.min = {0, 0};
    n.size = size;
    n.parentSize = size;
    n.world = Affine{};
    n.scale = scale;
    n.canvas = cgo.id;
    n.height = height;
    LayoutChildren(*cgo.transform, {0, 0}, size, Affine{}, scale, cgo.id, height);
}

// =============================== drawing ====================================
void UISystem::EmitNode(GameObject& go, UIDrawData& out) {
    auto nit = nodes_.find(go.id);
    if (nit == nodes_.end()) return;
    const Node& n = nit->second;

    auto corner = [&](float x, float y) {
        Vec2 c = n.world.Apply({x, y});
        return Vec2{c.x * n.scale, (float)n.height - c.y * n.scale};
    };
    auto rectCorners = [&](float x0, float y0, float x1, float y1, Vec2 out4[4]) {
        out4[0] = corner(x0, y1);
        out4[1] = corner(x1, y1);
        out4[2] = corner(x1, y0);
        out4[3] = corner(x0, y0);
    };
    const float x0 = n.min.x, y0 = n.min.y, x1 = n.min.x + n.size.x, y1 = n.min.y + n.size.y;
    AssetDatabase& db = AssetDatabase::Get();

    UIButton* button = go.GetComponent<UIButton>();
    Color tint{1, 1, 1, 1};
    if (button) {
        if (!button->interactable) tint = button->disabledColor;
        else if (pressed_ == go.id) tint = button->pressedColor;
        else if (hovered_ == go.id) tint = button->hoverColor;
        else tint = button->normalColor;
    }

    for (auto& cptr : go.Components()) {
        if (!cptr->enabled) continue;
        if (auto* img = dynamic_cast<UIImage*>(cptr.get())) {
            Texture* tex = nullptr;
            if (!img->sprite.empty()) {
                if (auto t = db.LoadTexture(img->sprite)) tex = t.get();
            }
            float fill = Clamp(img->fillAmount, 0, 1);
            if (fill <= 0.0f) continue;
            Vec2 p[4];
            rectCorners(x0, y0, x0 + (x1 - x0) * fill, y1, p);
            Color c{img->color.r * tint.r, img->color.g * tint.g, img->color.b * tint.b, img->color.a * tint.a};
            AddQuad(out, tex, p, 0, 0, fill, 1, c);
        } else if (auto* tg = dynamic_cast<UIToggle*>(cptr.get())) {
            Vec2 p[4];
            rectCorners(x0, y0, x1, y1, p);
            Color bg = tg->backgroundColor;
            if (!tg->interactable) bg.a *= 0.5f;
            if (pressed_ == go.id) bg = Color{bg.r * 0.8f, bg.g * 0.8f, bg.b * 0.8f, bg.a};
            else if (hovered_ == go.id) bg = Color{std::min(1.0f, bg.r * 1.25f), std::min(1.0f, bg.g * 1.25f), std::min(1.0f, bg.b * 1.25f), bg.a};
            AddQuad(out, nullptr, p, 0, 0, 1, 1, bg);
            if (tg->isOn) {
                float ix = n.size.x * 0.2f, iy = n.size.y * 0.2f;
                rectCorners(x0 + ix, y0 + iy, x1 - ix, y1 - iy, p);
                AddQuad(out, nullptr, p, 0, 0, 1, 1, tg->checkColor);
            }
        } else if (auto* sl = dynamic_cast<UISlider*>(cptr.get())) {
            float range = sl->maxValue - sl->minValue;
            float t = range != 0 ? Clamp((sl->value - sl->minValue) / range, 0, 1) : 0;
            float trackH = n.size.y * 0.3f, cy = (y0 + y1) * 0.5f;
            float hw = std::min(n.size.x * 0.5f, n.size.y * 0.8f);
            Vec2 p[4];
            rectCorners(x0, cy - trackH * 0.5f, x1, cy + trackH * 0.5f, p);
            AddQuad(out, nullptr, p, 0, 0, 1, 1, sl->backgroundColor);
            float hx = x0 + hw * 0.5f + (n.size.x - hw) * t;
            rectCorners(x0, cy - trackH * 0.5f, hx, cy + trackH * 0.5f, p);
            AddQuad(out, nullptr, p, 0, 0, 1, 1, sl->fillColor);
            Color hc = sl->handleColor;
            if (pressed_ == go.id) hc = Color{hc.r * 0.8f, hc.g * 0.8f, hc.b * 0.8f, hc.a};
            rectCorners(hx - hw * 0.5f, cy - n.size.y * 0.5f, hx + hw * 0.5f, cy + n.size.y * 0.5f, p);
            AddQuad(out, nullptr, p, 0, 0, 1, 1, hc);
        } else if (auto* tx = dynamic_cast<UIText*>(cptr.get())) {
            if (tx->text.empty() || tx->fontSize <= 0.5f) continue;
            float worldScale = std::sqrt(std::fabs(n.world.a * n.world.d - n.world.b * n.world.c));
            int px = (int)std::lround(tx->fontSize * n.scale * worldScale);
            auto atlas = FontLibrary::Get().Atlas(tx->font, std::max(px, 6));
            if (!atlas) continue;
            const float k = tx->fontSize / (float)atlas->pixelSize;   // atlas pixels -> canvas units

            struct G { const GlyphInfo* gi; float x; uint32_t cp; };
            std::vector<std::vector<G>> lines(1);
            float pen = 0;
            int lastSpace = -1;
            uint32_t prev = 0;
            const float maxW = tx->wrap ? n.size.x : 1e30f;
            for (size_t i = 0; i < tx->text.size();) {
                uint32_t cp = NextCodepoint(tx->text, i);
                if (cp == '\r') continue;
                if (cp == '\n') {
                    lines.emplace_back();
                    pen = 0;
                    lastSpace = -1;
                    prev = 0;
                    continue;
                }
                const GlyphInfo* gi = atlas->Glyph(cp);
                if (!gi) continue;
                float adv = gi->advance * k;
                if (prev) pen += atlas->Kerning(prev, cp) * k;
                auto& line = lines.back();
                if (pen + adv > maxW && !line.empty()) {
                    std::vector<G> carry;
                    if (lastSpace >= 0) {
                        carry.assign(line.begin() + lastSpace + 1, line.end());
                        line.resize((size_t)lastSpace);   // drop the space
                    }
                    float shift = carry.empty() ? pen : carry.front().x;
                    for (auto& g : carry) g.x -= shift;
                    pen -= shift;
                    if (carry.empty()) pen = 0;
                    lines.push_back(std::move(carry));
                    lastSpace = -1;
                }
                auto& cur = lines.back();
                cur.push_back({gi, pen, cp});
                if (cp == ' ') lastSpace = (int)cur.size() - 1;
                pen += adv;
                prev = cp;
            }

            const float lineH = atlas->lineHeight * k;
            const float total = lineH * (float)lines.size();
            int al = tx->alignment;
            int vert = al / 3, horiz = al % 3;
            float top = vert == 0 ? 0 : vert == 1 ? (n.size.y - total) * 0.5f : n.size.y - total;
            const bool axisAligned = std::fabs(n.world.b) < 1e-4f && std::fabs(n.world.c) < 1e-4f;
            for (size_t li = 0; li < lines.size(); ++li) {
                auto& line = lines[li];
                if (line.empty()) continue;
                float w = line.back().x + line.back().gi->advance * k;
                float left = horiz == 0 ? 0 : horiz == 1 ? (n.size.x - w) * 0.5f : n.size.x - w;
                float baseline = top + (float)li * lineH + atlas->ascent * k;
                for (auto& g : line) {
                    if (g.cp == ' ') continue;
                    float gx0 = left + g.x + g.gi->x0 * k, gx1 = left + g.x + g.gi->x1 * k;
                    float gy0 = baseline + g.gi->y0 * k, gy1 = baseline + g.gi->y1 * k;   // y down from the rect top
                    // To canvas space (y up).
                    float cx0 = n.min.x + gx0, cx1 = n.min.x + gx1;
                    float cyT = y1 - gy0, cyB = y1 - gy1;
                    Vec2 p[4] = {corner(cx0, cyT), corner(cx1, cyT), corner(cx1, cyB), corner(cx0, cyB)};
                    if (axisAligned) {
                        float ox = std::round(p[0].x) - p[0].x, oy = std::round(p[0].y) - p[0].y;
                        for (auto& q : p) { q.x += ox; q.y += oy; }
                    }
                    AddQuad(out, atlas->texture.get(), p, g.gi->u0, g.gi->v0, g.gi->u1, g.gi->v1, tx->color);
                }
            }
        }
    }
}

void UISystem::Build(Scene& scene, int width, int height, UIDrawData& out) {
    scene_ = &scene;
    ++buildCount_;
    builtW_ = width;
    builtH_ = height;
    nodes_.clear();
    drawOrder_.clear();
    out.width = width;
    out.height = height;
    out.vertices.clear();
    out.batches.clear();
    if (width <= 0 || height <= 0) return;

    // Root canvases (a Canvas below another Canvas is part of the parent's tree).
    std::vector<GameObject*> canvases;
    for (GameObject* go : scene.Objects()) {
        if (!go->GetComponent<Canvas>() || !go->ActiveInHierarchy()) continue;
        bool nested = false;
        for (Transform* t = go->transform->Parent(); t && !nested; t = t->Parent())
            if (t->gameObject->GetComponent<Canvas>()) nested = true;
        if (!nested) canvases.push_back(go);
    }
    std::stable_sort(canvases.begin(), canvases.end(), [](GameObject* a, GameObject* b) {
        return a->GetComponent<Canvas>()->sortOrder < b->GetComponent<Canvas>()->sortOrder;
    });
    for (GameObject* c : canvases) LayoutCanvas(scene, *c, width, height);
    for (ObjectId id : drawOrder_)
        if (GameObject* go = scene.Find(id)) EmitNode(*go, out);
    documents_.Build(scene, width, height, out);
}

// ============================= interaction ==================================
bool UISystem::Contains(const Node& n, Vec2 pixel) const {
    Vec2 canvas{pixel.x / n.scale, ((float)n.height - pixel.y) / n.scale};
    Affine inv;
    if (!n.world.Invert(inv)) return false;
    Vec2 l = inv.Apply(canvas);
    return l.x >= n.min.x && l.x <= n.min.x + n.size.x && l.y >= n.min.y && l.y <= n.min.y + n.size.y;
}

GameObject* UISystem::PickInternal(Scene& scene, Vec2 p, bool onlyRaycast) const {
    for (auto it = drawOrder_.rbegin(); it != drawOrder_.rend(); ++it) {
        GameObject* go = scene.Find(*it);
        if (!go) continue;
        bool target = !onlyRaycast;
        for (auto& c : go->Components()) {
            if (!c->enabled) continue;
            if (auto* i = dynamic_cast<UIImage*>(c.get())) target |= i->raycastTarget;
            else if (auto* t = dynamic_cast<UIText*>(c.get())) target |= t->raycastTarget;
            else if (dynamic_cast<UIToggle*>(c.get()) || dynamic_cast<UISlider*>(c.get()) || dynamic_cast<UIButton*>(c.get())) target = true;
        }
        if (!target) continue;
        auto nit = nodes_.find(*it);
        if (nit != nodes_.end() && Contains(nit->second, p)) return go;
    }
    return nullptr;
}

GameObject* UISystem::Pick(Scene& scene, Vec2 p) const { return PickInternal(scene, p, false); }

ObjectId UISystem::HandlerFor(Scene& scene, ObjectId id) const {
    for (GameObject* go = scene.Find(id); go;) {
        for (auto& c : go->Components()) {
            if (!c->enabled) continue;
            if (auto* b = dynamic_cast<UIButton*>(c.get())) { if (b->interactable) return go->id; }
            else if (auto* t = dynamic_cast<UIToggle*>(c.get())) { if (t->interactable) return go->id; }
            else if (auto* s = dynamic_cast<UISlider*>(c.get())) { if (s->interactable) return go->id; }
        }
        Transform* p = go->transform->Parent();
        go = p ? p->gameObject : nullptr;
    }
    return 0;
}

bool UISystem::SliderValueFromMouse(Scene& scene, ObjectId id, Vec2 mouse, float& out) const {
    auto nit = nodes_.find(id);
    GameObject* go = scene.Find(id);
    auto* sl = go ? go->GetComponent<UISlider>() : nullptr;
    if (nit == nodes_.end() || !sl) return false;
    const Node& n = nit->second;
    Affine inv;
    if (!n.world.Invert(inv)) return false;
    Vec2 l = inv.Apply({mouse.x / n.scale, ((float)n.height - mouse.y) / n.scale});
    float hw = std::min(n.size.x * 0.5f, n.size.y * 0.8f);
    float span = std::max(n.size.x - hw, 1e-3f);
    float t = Clamp((l.x - n.min.x - hw * 0.5f) / span, 0, 1);
    float v = sl->minValue + (sl->maxValue - sl->minValue) * t;
    if (sl->wholeNumbers) v = std::round(v);
    out = v;
    return true;
}

void UISystem::Reset() {
    documents_.Reset();
    builtW_ = builtH_ = 0;
    events_.clear();
    hovered_ = pressed_ = 0;
    pointerOver_ = false;
    prevDown_ = false;
}

void UISystem::Update(Scene& scene, Vec2 mouse, bool mouseDown, bool enabled) {
    bool overDocument = documents_.Update(scene, mouse, enabled);
    if (overDocument) {   // UI Toolkit documents are drawn on top: they take the pointer first
        pointerOver_ = true;
        hovered_ = 0;
        prevDown_ = mouseDown && enabled;
        return;
    }
    bool down = mouseDown && enabled;
    GameObject* hit = enabled ? PickInternal(scene, mouse, true) : nullptr;
    pointerOver_ = hit != nullptr || pressed_ != 0;
    hovered_ = hit ? HandlerFor(scene, hit->id) : 0;

    const bool pressEdge = down && !prevDown_;
    const bool releaseEdge = !down && prevDown_;
    prevDown_ = down;

    if (pressEdge) pressed_ = hovered_;

    if (pressed_) {
        GameObject* go = scene.Find(pressed_);
        if (!go) {
            pressed_ = 0;
        } else if (auto* sl = go->GetComponent<UISlider>()) {
            if (down) {
                float v;
                if (SliderValueFromMouse(scene, pressed_, mouse, v) && v != sl->value) {
                    sl->value = v;
                    events_.push_back({sl->id, UIEventKind::ValueChanged, v});
                }
            }
        }
    }

    if (releaseEdge && pressed_) {
        GameObject* go = scene.Find(pressed_);
        if (go && pressed_ == hovered_) {
            if (auto* b = go->GetComponent<UIButton>()) {
                events_.push_back({b->id, UIEventKind::Click, 0});
            } else if (auto* t = go->GetComponent<UIToggle>()) {
                t->isOn = !t->isOn;
                events_.push_back({t->id, UIEventKind::ValueChanged, t->isOn ? 1.0f : 0.0f});
            }
        }
        pressed_ = 0;
    }
}

std::vector<UIEvent> UISystem::TakeEvents() {
    std::vector<UIEvent> out;
    out.swap(events_);
    return out;
}

// =============================== queries ====================================
bool UISystem::ScreenCorners(ObjectId go, Vec2 out[4]) const {
    auto it = nodes_.find(go);
    if (it == nodes_.end()) return false;
    const Node& n = it->second;
    const float xs[4] = {n.min.x, n.min.x + n.size.x, n.min.x + n.size.x, n.min.x};
    const float ys[4] = {n.min.y + n.size.y, n.min.y + n.size.y, n.min.y, n.min.y};
    for (int i = 0; i < 4; ++i) {
        Vec2 c = n.world.Apply({xs[i], ys[i]});
        out[i] = {c.x * n.scale, (float)n.height - c.y * n.scale};
    }
    return true;
}

bool UISystem::ScreenRect(ObjectId go, Vec2& mn, Vec2& mx) const {
    Vec2 c[4];
    if (!ScreenCorners(go, c)) return false;
    mn = mx = c[0];
    for (int i = 1; i < 4; ++i) {
        mn = {std::min(mn.x, c[i].x), std::min(mn.y, c[i].y)};
        mx = {std::max(mx.x, c[i].x), std::max(mx.y, c[i].y)};
    }
    return true;
}

float UISystem::PixelsPerUnit(ObjectId go) const {
    auto it = nodes_.find(go);
    if (it == nodes_.end()) return 1.0f;
    const Node& n = it->second;
    float ws = std::sqrt(std::fabs(n.world.a * n.world.d - n.world.b * n.world.c));
    return n.scale * (ws > 1e-6f ? 1.0f : 1.0f);
}

bool UISystem::ParentSize(ObjectId go, Vec2& size) const {
    auto it = nodes_.find(go);
    if (it == nodes_.end()) return false;
    size = it->second.parentSize;
    return true;
}

void RegisterUIComponents() {
    ComponentRegistry::Register<Canvas>("Canvas");
    ComponentRegistry::Register<RectTransform>("RectTransform", false);   // added through the UI menu / by Canvas children
    ComponentRegistry::Register<UIImage>("UIImage");
    ComponentRegistry::Register<UIText>("UIText");
    ComponentRegistry::Register<UIButton>("UIButton");
    ComponentRegistry::Register<UIToggle>("UIToggle");
    ComponentRegistry::Register<UISlider>("UISlider");
}

}  // namespace prism
