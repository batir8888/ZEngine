// C# editor extensions (FR-EXT-01/05, FR-UI-06): [MenuItem] entries in the main and context menus with shortcuts and
// validation, EditorWindow instances drawn as dockable windows, the immediate-mode GUI backend used by
// GUILayout/EditorGUILayout, editor services ("editor.*" engine calls) and --execute-method.
#include <windows.h>
#include <shellapi.h>

#include <cfloat>
#include <cstdio>
#include <cstring>

#include "EditorApp.h"
#include "Gui.h"
#include "CanvasUITK.h"
#include "ImTk.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "UIToolkitHost.h"
#include "EditorUtil.h"
#include "prism/Assets.h"
#include "prism/Engine.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

namespace {

// ------------------------------------------------------------------ GUI backend
// Op codes mirror PrismEngine.GuiOp (managed/PrismEngine/EditorApi/Gui.cs).
// GuiOp: ImTk.h.

struct GuiState {
    bool active = false;             // inside a GUI pass (a window or inspector is being drawn)
    std::string lastText;            // the text of the last edited text field (GUILayout.TextField's result)
};
GuiState g_gui;

std::vector<std::string> SplitLines(const char* s) {
    std::vector<std::string> out;
    std::string cur;
    for (const char* p = s ? s : ""; *p; ++p) {
        if (*p == '\n') { out.push_back(cur); cur.clear(); }
        else cur += *p;
    }
    if (!cur.empty() || !out.empty()) out.push_back(cur);
    return out;
}


// ------------------------------------------------------------------ Scene view handles (Handles.* in C#)
struct SceneCtx {
    bool active = false;
    Mat4 viewProj;
    Vec3 camPos, camFwd, camRight, camUp;
    bool ortho = false;
    Vec2 min, size;
    UITKCanvas* dl = nullptr;   // the Scene view canvas (drawing and input)
    uitk::VisualElement* guiBox = nullptr;   // Handles.BeginGUI content (UI Toolkit, over the view)
    imtk::Gui guiTk;
    imtk::Gui* outerTk = nullptr;
    bool guiUsed = false;
    bool canInteract = false;   // mouse over the view, no camera drag or built-in gizmo
    int counter = 0;            // control ids, in call order
    // Interaction state (kept across frames).
    int hotId = 0, nextHot = 0;
    float nextHotDist = 1e9f;
    int activeId = 0;
    bool activeSeen = false;
    Vec2 startMouse;
    Vec3 startPos;
    float startRadius = 0, lastAngle = 0, pxPerUnit = 1;
    Vec2 dragScreenDir;
    bool guiOpen = false, guiHovered = false;
};
SceneCtx g_scene;

gui::Col32 ColorAt(const float* in, int i, float alphaMul = 1.0f) {
    auto c = [&](int k) { return (int)std::clamp(in[i + k] * 255.0f, 0.0f, 255.0f); };
    return gui::Rgba(c(0), c(1), c(2), (int)std::clamp(in[i + 3] * alphaMul * 255.0f, 0.0f, 255.0f));
}
Vec3 V3(const float* in, int i) { return {in[i], in[i + 1], in[i + 2]}; }

float Depth(const Vec3& p) { return Dot(p - g_scene.camPos, g_scene.camFwd); }

bool ToScreen(const Vec3& p, Vec2& s) {
    if (!g_scene.ortho && Depth(p) < 0.02f) return false;
    Vec3 n = g_scene.viewProj.Project(p);
    s = Vec2(g_scene.min.x + (n.x * 0.5f + 0.5f) * g_scene.size.x, g_scene.min.y + (0.5f - n.y * 0.5f) * g_scene.size.y);
    return true;
}

// Pixels per world unit at `p` (screen-parallel).
float PxPerUnit(const Vec3& p) {
    Vec2 a, b;
    if (!ToScreen(p, a) || !ToScreen(p + g_scene.camRight, b)) return 1.0f;
    float d = std::sqrt((b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y));
    return d > 1e-4f ? d : 1.0f;
}

float HandleSizeAt(const Vec3& p) { return 80.0f / PxPerUnit(p); }

void Segment(Vec3 a, Vec3 b, gui::Col32 col, float thickness) {
    if (!g_scene.ortho) {
        const float nearD = 0.02f;
        float da = Depth(a), db = Depth(b);
        if (da < nearD && db < nearD) return;
        if (da < nearD) a = a + (b - a) * ((nearD - da) / (db - da));
        else if (db < nearD) b = b + (a - b) * ((nearD - db) / (da - db));
    }
    Vec2 sa, sb;
    if (ToScreen(a, sa) && ToScreen(b, sb)) g_scene.dl->AddLine(sa, sb, col, std::max(1.0f, thickness));
}

void Basis(const Vec3& n, Vec3& u, Vec3& v) {
    Vec3 nn = Normalize(n);
    u = Normalize(Cross(nn, std::fabs(nn.y) < 0.99f ? Vec3{0, 1, 0} : Vec3{1, 0, 0}));
    v = Cross(nn, u);
}

std::vector<Vec3> ArcPoints(const Vec3& c, const Vec3& n, const Vec3& from, float angle, float r, int segments) {
    std::vector<Vec3> pts;
    Vec3 f = from - Normalize(n) * Dot(from, Normalize(n));
    f = Normalize(f);
    if (Length(f) < 1e-6f) { Vec3 v; Basis(n, f, v); }
    for (int i = 0; i <= segments; ++i) pts.push_back(c + Quat::AngleAxis(angle * (float)i / (float)segments, n).Rotate(f) * r);
    return pts;
}

std::vector<Vec3> CirclePoints(const Vec3& c, const Vec3& n, float r, int segments = 48) {
    Vec3 u, v;
    Basis(n, u, v);
    return ArcPoints(c, n, u, 360.0f, r, segments);
}

void Polyline(const std::vector<Vec3>& pts, gui::Col32 col, float thickness) {
    for (size_t i = 0; i + 1 < pts.size(); ++i) Segment(pts[i], pts[i + 1], col, thickness);
}

void FilledFan(const Vec3& c, const std::vector<Vec3>& rim, gui::Col32 col) {
    Vec2 sc;
    if (!ToScreen(c, sc)) return;
    for (size_t i = 0; i + 1 < rim.size(); ++i) {
        Vec2 a, b;
        if (ToScreen(rim[i], a) && ToScreen(rim[i + 1], b)) g_scene.dl->AddTriangleFilled(sc, a, b, col);
    }
}

float DistToSegment(Vec2 p, Vec2 a, Vec2 b) {
    float vx = b.x - a.x, vy = b.y - a.y, wx = p.x - a.x, wy = p.y - a.y;
    float l2 = vx * vx + vy * vy;
    float t = l2 > 1e-6f ? std::clamp((wx * vx + wy * vy) / l2, 0.0f, 1.0f) : 0.0f;
    float dx = a.x + vx * t - p.x, dy = a.y + vy * t - p.y;
    return std::sqrt(dx * dx + dy * dy);
}

float DistToPolyline(Vec2 m, const std::vector<Vec3>& pts) {
    float best = 1e9f;
    for (size_t i = 0; i + 1 < pts.size(); ++i) {
        Vec2 a, b;
        if (ToScreen(pts[i], a) && ToScreen(pts[i + 1], b)) best = std::min(best, DistToSegment(m, a, b));
    }
    return best;
}

// Hover bookkeeping: the nearest candidate of a frame becomes hot for the next one.
bool Hover(int id, float dist, float threshold) {
    if (g_scene.canInteract && g_scene.activeId == 0 && dist < threshold && dist < g_scene.nextHotDist) {
        g_scene.nextHot = id;
        g_scene.nextHotDist = dist;
    }
    return g_scene.hotId == id || g_scene.activeId == id;
}

bool BeginDrag(int id) {
    if (g_scene.activeId == 0 && g_scene.hotId == id && g_scene.canInteract && g_scene.dl->Clicked(0)) {
        g_scene.activeId = id;
        g_scene.startMouse = g_scene.dl->mouse;
        return true;
    }
    return false;
}

bool Dragging(int id) {
    if (g_scene.activeId != id) return false;
    g_scene.activeSeen = true;
    if (!g_scene.dl->Down(0)) { g_scene.activeId = 0; return false; }
    return true;
}

void DrawCap(int kind, Vec2 s, float px, gui::Col32 col) {
    float h = std::max(3.0f, px * 0.5f);
    UITKCanvas* dl = g_scene.dl;
    switch (kind) {
    case 1: dl->AddRect(Vec2(s.x - h, s.y - h), Vec2(s.x + h, s.y + h), col, 0, 0, 1.5f); break;
    case 2: dl->AddCircle(s, h, col, 24, 1.5f); break;
    case 3: case 6: dl->AddCircleFilled(s, h, col, 20); break;
    default: dl->AddRectFilled(Vec2(s.x - h, s.y - h), Vec2(s.x + h, s.y + h), col); break;
    }
}

const gui::Col32 kHotColor = gui::Rgba(255, 220, 80, 255);
const gui::Col32 kAxisColors[3] = {gui::Rgba(220, 64, 56, 255), gui::Rgba(140, 210, 74, 255), gui::Rgba(60, 135, 235, 255)};

// One axis slider: line from p along dir (world length `len`) with a cap. Writes the dragged position to `out`.
bool SliderHandle(int id, const Vec3& p, const Vec3& dir, float len, gui::Col32 col, int cap, float* out) {
    Vec3 tip = p + dir * len;
    Vec2 sp, st;
    bool vis = ToScreen(p, sp) && ToScreen(tip, st);
    Vec2 m = g_scene.dl->mouse;
    bool hot = vis && Hover(id, DistToSegment(m, sp, st), 7.0f);
    if (BeginDrag(id) && vis) {
        g_scene.startPos = p;
        float dx = st.x - sp.x, dy = st.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
        g_scene.dragScreenDir = l > 1e-4f ? Vec2(dx / l, dy / l) : Vec2(1, 0);
        g_scene.pxPerUnit = l > 1e-4f ? l / len : PxPerUnit(p);
    }
    bool changed = false;
    if (Dragging(id)) {
        Vec2 cur = g_scene.dl->mouse;
        float along = ((cur.x - g_scene.startMouse.x) * g_scene.dragScreenDir.x + (cur.y - g_scene.startMouse.y) * g_scene.dragScreenDir.y) / g_scene.pxPerUnit;
        Vec3 r = g_scene.startPos + dir * along;
        out[0] = r.x; out[1] = r.y; out[2] = r.z;
        changed = true;
    }
    if (vis) {
        gui::Col32 c = hot ? kHotColor : col;
        Segment(p, tip, c, 2.0f);
        if (cap == 5 || cap == 6 || cap == 0) {   // arrow head as a small filled triangle
            float dx = st.x - sp.x, dy = st.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
            if (l > 1e-3f) {
                dx /= l; dy /= l;
                g_scene.dl->AddTriangleFilled(Vec2(st.x + dx * 10, st.y + dy * 10), Vec2(st.x - dy * 5, st.y + dx * 5), Vec2(st.x + dy * 5, st.y - dx * 5), c);
            }
        } else {
            DrawCap(cap, st, 9.0f, c);
        }
    }
    return changed;
}

int SceneOp(int op, const char* text, const float* in, int count, float* out) {
    if (!g_scene.active) {
        if (op == 216 && out) out[0] = 1.0f;
        return -1;
    }
    auto need = [&](int n) { return in && count >= n; };
    UITKCanvas& io = *g_scene.dl;
    int id = ++g_scene.counter;
    switch (op) {
    case 200:   // Line: rgba a b thickness
        if (need(10)) Segment(V3(in, 4), V3(in, 7), ColorAt(in, 0), count > 10 ? in[10] : 1.0f);
        return 0;
    case 201:   // WireDisc: rgba c n r thickness
        if (need(11)) Polyline(CirclePoints(V3(in, 4), V3(in, 7), in[10]), ColorAt(in, 0), count > 11 ? in[11] : 1.0f);
        return 0;
    case 202:   // WireArc: rgba c n from angle r thickness
        if (need(15)) Polyline(ArcPoints(V3(in, 4), V3(in, 7), V3(in, 10), in[13], in[14], std::max(4, (int)std::fabs(in[13]) / 6)), ColorAt(in, 0), count > 15 ? in[15] : 1.0f);
        return 0;
    case 203:   // SolidDisc: rgba c n r
        if (need(11)) FilledFan(V3(in, 4), CirclePoints(V3(in, 4), V3(in, 7), in[10]), ColorAt(in, 0));
        return 0;
    case 204:   // SolidArc: rgba c n from angle r
        if (need(15)) FilledFan(V3(in, 4), ArcPoints(V3(in, 4), V3(in, 7), V3(in, 10), in[13], in[14], std::max(4, (int)std::fabs(in[13]) / 6)), ColorAt(in, 0));
        return 0;
    case 205: {   // Label: rgba p
        Vec2 s;
        if (need(7) && ToScreen(V3(in, 4), s) && text) {
            g_scene.dl->AddText(Vec2(s.x + 7, s.y - 7), gui::Rgba(0, 0, 0, 180), text);
            g_scene.dl->AddText(Vec2(s.x + 6, s.y - 8), ColorAt(in, 0), text);
        }
        return 0;
    }
    case 206: {   // DottedLine: rgba a b dash
        Vec2 a, b;
        if (!need(10) || !ToScreen(V3(in, 4), a) || !ToScreen(V3(in, 7), b)) return 0;
        float dash = std::max(2.0f, count > 10 ? in[10] : 4.0f);
        float dx = b.x - a.x, dy = b.y - a.y, l = std::sqrt(dx * dx + dy * dy);
        for (float t = 0; t < l; t += dash * 2) {
            float t1 = std::min(l, t + dash);
            g_scene.dl->AddLine(Vec2(a.x + dx * t / l, a.y + dy * t / l), Vec2(a.x + dx * t1 / l, a.y + dy * t1 / l), ColorAt(in, 0), 1.0f);
        }
        return 0;
    }
    case 207: {   // Polyline: rgba width points...
        if (!need(11)) return 0;
        std::vector<Vec3> pts;
        for (int i = 5; i + 2 < count; i += 3) pts.push_back(V3(in, i));
        Polyline(pts, ColorAt(in, 0), in[4]);
        return 0;
    }
    case 210: {   // FreeMoveHandle: rgba p size cap -> p
        if (!need(9)) return 0;
        Vec3 p = V3(in, 4);
        Vec2 s;
        if (!ToScreen(p, s)) return 0;
        float ppu = PxPerUnit(p), px = std::max(8.0f, in[7] * ppu);
        Vec2 m = io.mouse;
        float d = std::sqrt((m.x - s.x) * (m.x - s.x) + (m.y - s.y) * (m.y - s.y));
        bool hot = Hover(id, d, std::max(7.0f, px * 0.6f));
        if (BeginDrag(id)) { g_scene.startPos = p; g_scene.pxPerUnit = ppu; }
        int changed = 0;
        if (Dragging(id)) {
            float dx = (io.mouse.x - g_scene.startMouse.x) / g_scene.pxPerUnit, dy = (io.mouse.y - g_scene.startMouse.y) / g_scene.pxPerUnit;
            Vec3 r = g_scene.startPos + g_scene.camRight * dx - g_scene.camUp * dy;
            if (out) { out[0] = r.x; out[1] = r.y; out[2] = r.z; }
            changed = 1;
        }
        DrawCap((int)in[8], s, px, hot ? kHotColor : ColorAt(in, 0));
        return changed;
    }
    case 211: {   // Slider: rgba p dir size cap -> p
        if (!need(12)) return 0;
        float tmp[3] = {in[4], in[5], in[6]};
        bool changed = SliderHandle(id, V3(in, 4), Normalize(V3(in, 7)), in[10], ColorAt(in, 0), (int)in[11], tmp);
        if (changed && out) { out[0] = tmp[0]; out[1] = tmp[1]; out[2] = tmp[2]; }
        return changed ? 1 : 0;
    }
    case 212: {   // PositionHandle: p q -> p
        if (!need(7)) return 0;
        Vec3 p = V3(in, 0);
        Quat q{in[3], in[4], in[5], in[6]};
        float len = HandleSizeAt(p);
        const Vec3 axes[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
        float tmp[3] = {p.x, p.y, p.z};
        bool changed = false;
        for (int a = 0; a < 3; ++a) {
            int aid = a == 0 ? id : ++g_scene.counter;
            if (SliderHandle(aid, p, Normalize(q.Rotate(axes[a])), len, kAxisColors[a], 5, tmp)) changed = true;
        }
        // Centre: free move in the view plane.
        int cid = ++g_scene.counter;
        Vec2 s;
        if (ToScreen(p, s)) {
            Vec2 m = io.mouse;
            float d = std::max(std::fabs(m.x - s.x), std::fabs(m.y - s.y));
            bool hot = Hover(cid, d, 7.0f);
            if (BeginDrag(cid)) { g_scene.startPos = p; g_scene.pxPerUnit = PxPerUnit(p); }
            if (Dragging(cid)) {
                float dx = (io.mouse.x - g_scene.startMouse.x) / g_scene.pxPerUnit, dy = (io.mouse.y - g_scene.startMouse.y) / g_scene.pxPerUnit;
                Vec3 r = g_scene.startPos + g_scene.camRight * dx - g_scene.camUp * dy;
                tmp[0] = r.x; tmp[1] = r.y; tmp[2] = r.z;
                changed = true;
            }
            g_scene.dl->AddRect(Vec2(s.x - 5, s.y - 5), Vec2(s.x + 5, s.y + 5), hot ? kHotColor : gui::Rgba(220, 220, 220, 230), 0, 0, 1.5f);
        }
        if (changed && out) { out[0] = tmp[0]; out[1] = tmp[1]; out[2] = tmp[2]; }
        return changed ? 1 : 0;
    }
    case 213: {   // RotationHandle: p q -> axis, delta degrees
        if (!need(7)) return 0;
        Vec3 p = V3(in, 0);
        Quat q{in[3], in[4], in[5], in[6]};
        float r = HandleSizeAt(p);
        const Vec3 axes[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
        Vec2 c;
        bool vis = ToScreen(p, c);
        int result = 0;
        for (int a = 0; a < 3; ++a) {
            int aid = a == 0 ? id : ++g_scene.counter;
            Vec3 axis = Normalize(q.Rotate(axes[a]));
            std::vector<Vec3> ring = CirclePoints(p, axis, r, 64);
            bool hot = vis && Hover(aid, DistToPolyline(io.mouse, ring), 6.0f);
            if (BeginDrag(aid) && vis) g_scene.lastAngle = std::atan2(io.mouse.y - c.y, io.mouse.x - c.x);
            if (Dragging(aid) && vis) {
                float ang = std::atan2(io.mouse.y - c.y, io.mouse.x - c.x);
                float delta = ang - g_scene.lastAngle;
                while (delta > kPi) delta -= 2 * kPi;
                while (delta < -kPi) delta += 2 * kPi;
                g_scene.lastAngle = ang;
                float deg = delta * 180.0f / kPi * (Dot(axis, g_scene.camFwd) > 0 ? 1.0f : -1.0f);
                if (deg != 0 && out) { out[0] = (float)a; out[1] = deg; result = 1; }
            }
            Polyline(ring, hot ? kHotColor : kAxisColors[a], 2.0f);
        }
        if (vis) g_scene.dl->AddCircle(c, 80.0f * 1.1f, gui::Rgba(200, 200, 200, 120), 64, 1.0f);
        return result;
    }
    case 214: {   // RadiusHandle: rgba p q r -> r
        if (!need(12)) return 0;
        Vec3 p = V3(in, 4);
        Quat q{in[7], in[8], in[9], in[10]};
        float radius = std::max(in[11], 0.0f);
        gui::Col32 col = ColorAt(in, 0);
        Polyline(CirclePoints(p, q.Rotate({1, 0, 0}), radius), col, 1.0f);
        Polyline(CirclePoints(p, q.Rotate({0, 1, 0}), radius), col, 1.0f);
        Polyline(CirclePoints(p, q.Rotate({0, 0, 1}), radius), col, 1.0f);
        Polyline(CirclePoints(p, g_scene.camFwd, radius), col, 1.5f);
        const Vec3 dirs[4] = {g_scene.camRight, g_scene.camRight * -1.0f, g_scene.camUp, g_scene.camUp * -1.0f};
        int result = 0;
        Vec2 sp;
        bool visP = ToScreen(p, sp);
        for (int k = 0; k < 4; ++k) {
            int hid = k == 0 ? id : ++g_scene.counter;
            Vec3 h = p + dirs[k] * radius;
            Vec2 sh;
            if (!visP || !ToScreen(h, sh)) continue;
            float d = std::sqrt((io.mouse.x - sh.x) * (io.mouse.x - sh.x) + (io.mouse.y - sh.y) * (io.mouse.y - sh.y));
            bool hot = Hover(hid, d, 7.0f);
            if (BeginDrag(hid)) {
                g_scene.startRadius = radius;
                float dx = sh.x - sp.x, dy = sh.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
                g_scene.dragScreenDir = l > 1e-3f ? Vec2(dx / l, dy / l) : Vec2(1, 0);
                g_scene.pxPerUnit = l > 1e-3f && radius > 1e-4f ? l / radius : PxPerUnit(p);
            }
            if (Dragging(hid)) {
                float along = ((io.mouse.x - g_scene.startMouse.x) * g_scene.dragScreenDir.x + (io.mouse.y - g_scene.startMouse.y) * g_scene.dragScreenDir.y) / g_scene.pxPerUnit;
                if (out) out[0] = std::max(0.0f, g_scene.startRadius + along);
                result = 1;
            }
            DrawCap(0, sh, 7.0f, hot ? kHotColor : col);
        }
        return result;
    }
    case 215: {   // Button: rgba p size pickSize cap -> clicked
        if (!need(10)) return 0;
        Vec3 p = V3(in, 4);
        Vec2 s;
        if (!ToScreen(p, s)) return 0;
        float ppu = PxPerUnit(p), px = std::max(6.0f, in[7] * ppu), pick = std::max(6.0f, in[8] * ppu);
        float d = std::sqrt((io.mouse.x - s.x) * (io.mouse.x - s.x) + (io.mouse.y - s.y) * (io.mouse.y - s.y));
        bool hot = Hover(id, d, pick);
        BeginDrag(id);
        int clicked = 0;
        if (g_scene.activeId == id) {
            g_scene.activeSeen = true;
            if (!g_scene.dl->Down(0)) { clicked = hot && d < pick ? 1 : 0; g_scene.activeId = 0; }
        }
        DrawCap((int)in[9], s, px, hot ? kHotColor : ColorAt(in, 0));
        return clicked;
    }
    case 216:   // HandleSize: p -> size
        if (need(3) && out) out[0] = HandleSizeAt(V3(in, 0));
        return 0;
    case 217: {   // WorldToGUIPoint: p -> xy
        Vec2 s(0, 0);
        if (need(3) && ToScreen(V3(in, 0), s) && out) { out[0] = s.x - g_scene.min.x; out[1] = s.y - g_scene.min.y; }
        return 0;
    }
    case 219: {   // Cap: rgba p size kind
        Vec2 s;
        if (need(9) && ToScreen(V3(in, 4), s)) DrawCap((int)in[8], s, std::max(6.0f, in[7] * PxPerUnit(V3(in, 4))), ColorAt(in, 0));
        return 0;
    }
    case 230:   // BeginGUI: the following GUI calls build UI Toolkit elements in a box over the view
        if (!g_scene.guiOpen && g_scene.guiBox) {
            g_scene.guiOpen = g_scene.guiUsed = true;
            g_scene.outerTk = imtk::g_tk;
            imtk::Begin(g_scene.guiTk, g_scene.guiBox, false);
            imtk::g_tk = &g_scene.guiTk;
        }
        return 0;
    case 231:   // EndGUI
        if (g_scene.guiOpen) {
            imtk::End(g_scene.guiTk);
            imtk::g_tk = g_scene.outerTk;
            g_scene.guiOpen = false;
        }
        return 0;
    default: return 0;
    }
}

int GuiCall(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap) {
    if (op >= 200 && op < 300) return SceneOp(op, text, in, count, out);
    if (op == OpLastText) {
        if (sbuf && scap > 0) {
            size_t n = std::min<size_t>(g_gui.lastText.size(), (size_t)scap - 1);
            std::memcpy(sbuf, g_gui.lastText.data(), n);
            sbuf[n] = 0;
        }
        return (int)g_gui.lastText.size();
    }
    if (imtk::g_tk) {
        std::string tl = label ? label : "";
        bool right = !tl.empty() && tl[0] == '\x02';
        if (right) tl.erase(0, 1);
        int r = imtk::Call(op, tl, right, text, in, count, out);
        if (op == OpTextField || op == OpTextArea) g_gui.lastText = imtk::LastText();
        return r;
    }
    return -1;   // no GUI pass
}

imtk::Gui g_passTk;
bool g_passFocused = false, g_passHovered = false;

void BeginGuiPass() {
    if (imtk::g_into && !imtk::g_tk) {   // a toolkit pass (script windows, inspectors, settings pages)
        imtk::Begin(g_passTk, imtk::g_into, false);
        g_passTk.focused = g_passFocused;
        g_passTk.hovered = g_passHovered;
        imtk::g_tk = &g_passTk;
        g_gui.active = true;
    }
}

// Closes whatever a script left open (exceptions in OnGUI, unbalanced Begin/End calls).
void EndGuiPass() {
    if (imtk::g_tk == &g_passTk) {
        imtk::End(g_passTk);
        imtk::g_tk = nullptr;
        g_gui.active = false;
    }
}

// "%#&_" shortcut spec -> modifiers + key (virtual-key code).
struct Shortcut { bool ctrl = false, shift = false, alt = false; int key = gui::KeyNone; std::string display; };

Shortcut ParseShortcut(const std::string& spec) {
    Shortcut s;
    size_t i = 0;
    for (; i < spec.size(); ++i) {
        char c = spec[i];
        if (c == '%' || c == '^') s.ctrl = true;
        else if (c == '#') s.shift = true;
        else if (c == '&') s.alt = true;
        else if (c == '_') {}
        else break;
    }
    std::string k = spec.substr(i);
    for (auto& ch : k) ch = (char)toupper((unsigned char)ch);
    if (k.size() == 1 && k[0] >= 'A' && k[0] <= 'Z') s.key = (gui::Letter('A') + (k[0] - 'A'));
    else if (k.size() == 1 && k[0] >= '0' && k[0] <= '9') s.key = (gui::Digit(0) + (k[0] - '0'));
    else if (k.size() >= 2 && k[0] == 'F' && std::isdigit((unsigned char)k[1])) {
        int n = std::atoi(k.c_str() + 1);
        if (n >= 1 && n <= 12) s.key = (gui::Function(1) + (n - 1));
    } else {
        static const std::pair<const char*, int> named[] = {
            {"LEFT", gui::KeyLeft}, {"RIGHT", gui::KeyRight}, {"UP", gui::KeyUp}, {"DOWN", gui::KeyDown},
            {"HOME", gui::KeyHome}, {"END", gui::KeyEnd}, {"PGUP", gui::KeyPageUp}, {"PGDN", gui::KeyPageDown},
            {"INS", gui::KeyInsert}, {"DEL", gui::KeyDelete}, {"TAB", gui::KeyTab}, {"SPACE", gui::KeySpace},
            {"BACKSPACE", gui::KeyBackspace}};
        for (auto& [name, key] : named) if (k == name) s.key = key;
    }
    if (s.key == gui::KeyNone) return s;
    if (s.ctrl) s.display += "Ctrl+";
    if (s.shift) s.display += "Shift+";
    if (s.alt) s.display += "Alt+";
    s.display += gui::KeyName(s.key);
    return s;
}

}  // namespace

// ------------------------------------------------------------------ hooks & services
void EditorApp::InstallEditorHooks() {
    EditorHooks hooks;
    hooks.gui = GuiCall;
    hooks.service = [this](const std::string& s, const std::string& a1, const std::string& a2, float f, float& r, std::string& out) {
        return EditorService(s, a1, a2, f, r, out);
    };
    SetEditorHooks(std::move(hooks));
}

int EditorApp::EditorService(const std::string& s, const std::string& a1, const std::string& a2, float f, float& r, std::string& out) {
    Engine& e = Engine::Get();
    auto& db = AssetDatabase::Get();
    bool editing = e.State() == PlayState::Edit;

    if (s == "editor.selection.active") { out = selected_ ? std::to_string(selected_) : ""; return 1; }
    if (s == "editor.window.root") {   // EditorWindow.rootVisualElement
        uitk::VisualElement* root = ScriptWindowRoot(std::atoi(a1.c_str()));
        r = root ? (float)root->Handle() : 0.0f;
        return 1;
    }
    if (s == "editor.selection.all") {
        for (GameObject* go : SelectedObjects()) out += (out.empty() ? "" : ",") + std::to_string(go->id);
        return 1;
    }
    if (s == "editor.selection.set") {
        std::vector<ObjectId> ids;
        size_t p = 0;
        while (p < a1.size()) {
            size_t q = a1.find(',', p);
            std::string tok = a1.substr(p, q == std::string::npos ? std::string::npos : q - p);
            if (!tok.empty()) {
                ObjectId id = (ObjectId)std::strtoul(tok.c_str(), nullptr, 10);
                if (id && e.GetScene().Find(id)) ids.push_back(id);
            }
            if (q == std::string::npos) break;
            p = q + 1;
        }
        Select(ids.empty() ? 0 : ids[0]);
        for (size_t i = 1; i < ids.size(); ++i) extraSelection_.push_back(ids[i]);
        return 1;
    }
    if (s == "editor.selection.asset") { out = selectedAsset_; return 1; }
    if (s == "editor.tool.get") { out = tool_ == Tool::Custom ? customTool_ : std::string(); return 1; }
    if (s == "editor.tool.set") { SetCustomTool(a1); return 1; }

    if (s == "editor.undo.record") {
        changeLabel_ = a1.empty() ? "Script Change" : a1;
        if (editing) e.MarkSceneDirty();
        changedThisFrame_ = true;
        return 1;
    }
    if (s == "editor.undo.name") { if (!a1.empty()) changeLabel_ = a1; return 1; }
    if (s == "editor.undo.undo") { DoUndo(); return 1; }
    if (s == "editor.undo.redo") { DoRedo(); return 1; }
    if (s == "editor.setDirty") { if (editing) e.MarkSceneDirty(); changedThisFrame_ = true; return 1; }

    if (s == "editor.play.enter") { pendingPlay_ = 1; return 1; }   // applied between frames, never inside a script callback
    if (s == "editor.play.exit") { pendingPlay_ = -1; return 1; }
    if (s == "editor.play.isPaused") { r = e.State() == PlayState::Paused ? 1.0f : 0.0f; return 1; }
    if (s == "editor.play.pause") { if (!editing) e.SetPaused(f != 0); return 1; }
    if (s == "editor.play.step") { if (e.State() == PlayState::Paused) e.RequestStep(); return 1; }
    if (s == "editor.time") {
        r = (float)std::chrono::duration<double>(std::chrono::steady_clock::now() - startTime_).count();
        return 1;
    }
    if (s == "editor.applicationPath") {
        wchar_t exe[MAX_PATH];
        GetModuleFileNameW(nullptr, exe, MAX_PATH);
        out = Narrow(exe);
        return 1;
    }
    if (s == "editor.exit") {
        exitCode_ = (int)f;
        exitRequested_ = true;
        if (!batch_) window_.RequestClose();
        return 1;
    }
    if (s == "editor.status") { SetStatus(a1); return 1; }
    if (s == "editor.progress") {
        progress_ = f;
        progressText_ = f < 0 ? std::string() : a1;
        return 1;
    }
    if (s == "editor.dialog") {
        // payload: message \x1f ok \x1f cancel \x1f alt
        std::vector<std::string> parts;
        size_t p = 0;
        while (true) {
            size_t q = a2.find('\x1f', p);
            parts.push_back(a2.substr(p, q == std::string::npos ? std::string::npos : q - p));
            if (q == std::string::npos) break;
            p = q + 1;
        }
        parts.resize(4);
        bool hasCancel = !parts[2].empty(), hasAlt = !parts[3].empty();
        if (batch_ || automation_ || ephemeral_ || !window_.Handle()) {
            Log::Info("Dialog '{}': {} -> {}", a1, parts[0], parts[1]);
            r = 0;
            return 1;
        }
        std::string msg = parts[0] + "\n\n[" + parts[1] + "]" + (hasCancel ? " = Yes" : "");
        if (hasCancel || hasAlt) {
            msg = parts[0] + "\n\nYes = " + parts[1];
            if (hasAlt) msg += ", No = " + parts[3];
            if (hasCancel) msg += ", Cancel = " + parts[2];
        }
        UINT type = hasAlt ? MB_YESNOCANCEL : hasCancel ? MB_OKCANCEL : MB_OK;
        int res = MessageBoxW(window_.Handle(), Widen(msg).c_str(), Widen(a1).c_str(), type | MB_ICONINFORMATION);
        r = res == IDYES || res == IDOK ? 0.0f : res == IDNO ? 2.0f : 1.0f;
        return 1;
    }
    if (s == "editor.reveal") { RevealInExplorer(db.AbsolutePath(a1)); return 1; }
    if (s == "editor.open") { OpenWithShell(fs::path(Widen(a1)).is_absolute() ? fs::path(Widen(a1)) : db.AbsolutePath(a1)); return 1; }
    if (s == "editor.pickFolder") {
        if (batch_ || automation_) return 1;
        if (auto pth = PickFolder(window_.Handle(), Widen(a1.empty() ? std::string("Select folder") : a1).c_str())) out = Narrow(pth->wstring());
        return 1;
    }

    if (s == "editor.assets.refresh") { db.Refresh(); return 1; }
    if (s == "editor.assets.save") { return 1; }
    if (s == "editor.assets.guidOf") {
        if (const AssetRecord* rec = db.FindByPath(a1)) out = rec->guid.ToString();
        return 1;
    }
    if (s == "editor.assets.pathOf") {
        if (const AssetRecord* rec = db.FindByGuid(Guid::Parse(a1))) out = rec->path;
        return 1;
    }
    if (s == "editor.assets.isFolder") {
        std::error_code ec;
        r = !a1.empty() && (a1 == "Assets" || a1.rfind("Assets/", 0) == 0) && fs::is_directory(db.AbsolutePath(a1), ec) ? 1.0f : 0.0f;
        return 1;
    }
    if (s == "editor.assets.createFolder") {
        std::string p = db.UniquePath(a1.empty() ? "Assets" : a1, a2.empty() ? "New Folder" : a2, "");
        std::error_code ec;
        if (!fs::create_directories(db.AbsolutePath(p), ec)) return 1;
        db.Refresh();
        if (const AssetRecord* rec = db.FindByPath(p)) out = rec->guid.ToString();
        return 1;
    }
    if (s == "editor.assets.all") {
        for (auto& rec : db.All()) if (!rec.isFolder) out += rec.path + "\n";
        return 1;
    }
    if (s == "editor.assets.find") {
        // "t:Type name words"; folders separated by '\n'.
        std::vector<std::string> words, types, folders = SplitLines(a2.c_str());
        std::string tok;
        auto lower = [](std::string x) { for (auto& c : x) c = (char)tolower((unsigned char)c); return x; };
        for (size_t i = 0; i <= a1.size(); ++i) {
            if (i == a1.size() || a1[i] == ' ') {
                if (!tok.empty()) {
                    if (tok.rfind("t:", 0) == 0) types.push_back(lower(tok.substr(2)));
                    else words.push_back(lower(tok));
                }
                tok.clear();
            } else tok += a1[i];
        }
        for (auto& rec : db.All()) {
            if (rec.isFolder && types.empty()) continue;
            if (!folders.empty()) {
                bool in = false;
                for (auto& fo : folders) if (!fo.empty() && rec.path.rfind(fo + "/", 0) == 0) in = true;
                if (!in) continue;
            }
            if (!types.empty()) {
                std::string tn = lower(AssetTypeName(rec.type));
                bool ok = false;
                for (auto& t : types) if (t == tn || (t == "script" && tn == "monoscript") || (t == "texture2d" && tn == "texture")) ok = true;
                if (!ok) continue;
            }
            std::string name = lower(Narrow(fs::path(Widen(rec.path)).stem().wstring()));
            bool ok = true;
            for (auto& w : words) if (name.find(w) == std::string::npos) ok = false;
            if (ok) out += rec.guid.ToString() + "\n";
        }
        return 1;
    }
    return 0;
}

// ------------------------------------------------------------------ menus
void EditorApp::RefreshScriptMenus() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == scriptMenusGen_) return;
    scriptMenusGen_ = gen;
    scriptMenus_.clear();
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "editorMenus"}})) : Json();
    if (!list.is_array()) return;
    for (auto& m : list) {
        ScriptMenuItem item;
        item.path = m.value("path", std::string());
        item.priority = m.value("priority", 1000);
        item.validate = m.value("validate", false);
        Shortcut sc = ParseShortcut(m.value("shortcut", std::string()));
        item.key = (int)sc.key;
        item.ctrl = sc.ctrl;
        item.shift = sc.shift;
        item.alt = sc.alt;
        item.shortcut = sc.display;
        if (!item.path.empty()) scriptMenus_.push_back(std::move(item));
    }
}

bool EditorApp::InvokeScriptMenu(const std::string& path, uint32_t contextComp) {
    Engine& e = Engine::Get();
    Json cmd = Json::object({{"cmd", "menuInvoke"}, {"path", path}});
    if (contextComp) cmd["context"] = contextComp;
    Json r = e.Scripts().Call(cmd);
    return r.is_object() && r.value("ok", false);
}

bool EditorApp::DrawScriptMenuItems(const std::string& prefix, uint32_t contextComp, bool separatorFirst) {
    RefreshScriptMenus();
    Engine& e = Engine::Get();
    bool any = false;
    int lastPriority = INT32_MIN;
    std::vector<std::string> submenus;
    for (auto& item : scriptMenus_) {
        if (item.path.size() <= prefix.size() || item.path.compare(0, prefix.size(), prefix) != 0) continue;
        std::string rest = item.path.substr(prefix.size());
        size_t slash = rest.find('/');
        std::string sub = slash == std::string::npos ? std::string() : rest.substr(0, slash);
        if (!sub.empty() && std::find(submenus.begin(), submenus.end(), sub) != submenus.end()) continue;
        if (!any && separatorFirst) menu::Separator();
        else if (any && item.priority - lastPriority > 10) menu::Separator();   // priority gap = group separator
        any = true;
        lastPriority = item.priority;
        if (!sub.empty()) {
            submenus.push_back(sub);
            if (menu::BeginMenu(sub.c_str())) {
                DrawScriptMenuItems(prefix + sub + "/", contextComp, false);
                menu::EndMenu();
            }
            continue;
        }
        bool enabled = true;
        if (item.validate) {
            Json cmd = Json::object({{"cmd", "menuValidate"}, {"path", item.path}});
            if (contextComp) cmd["context"] = contextComp;
            Json r = e.Scripts().Call(cmd);
            enabled = r.is_object() && r.value("ok", false);
        }
        if (menu::MenuItem(rest.c_str(), ShortcutText("Menu/" + item.path), false, enabled))
            pendingMenu_.push_back({item.path, contextComp});   // run after the menu closes (scripts may open windows)
    }
    return any;
}

void EditorApp::DrawScriptTopMenus() {
    RefreshScriptMenus();
    static const char* builtin[] = {"File", "Edit", "Assets", "GameObject", "Window", "Help", "CONTEXT"};
    std::vector<std::string> tops;
    for (auto& item : scriptMenus_) {
        size_t slash = item.path.find('/');
        if (slash == std::string::npos) continue;
        std::string top = item.path.substr(0, slash);
        bool isBuiltin = false;
        for (const char* b : builtin) if (top == b) isBuiltin = true;
        if (!isBuiltin && std::find(tops.begin(), tops.end(), top) == tops.end()) tops.push_back(top);
    }
    for (auto& top : tops)
        if (menu::BeginMenu(top.c_str())) {
            DrawScriptMenuItems(top + "/", 0, false);
            menu::EndMenu();
        }
}

void EditorApp::HandleScriptShortcuts() {
    RefreshScriptMenus();
    gui::IO& io = gui::GetIO();
    if (io.WantTextInput) return;
    for (auto& item : scriptMenus_) {
        if (item.key == 0 || item.path.rfind("CONTEXT/", 0) == 0) continue;
        if (item.ctrl != io.KeyCtrl || item.shift != io.KeyShift || item.alt != io.KeyAlt) continue;
        if (gui::IsKeyPressed(item.key, false)) pendingMenu_.push_back({item.path, 0});
    }
}

void EditorApp::RunPendingScriptMenus() {
    auto work = std::move(pendingMenu_);
    pendingMenu_.clear();
    for (auto& [path, ctx] : work) {
        if (!InvokeScriptMenu(path, ctx)) continue;
        if (Engine::Get().State() == PlayState::Edit) { changedThisFrame_ = true; if (changeLabel_.empty()) changeLabel_ = path; }
    }
}

// ------------------------------------------------------------------ windows
void EditorApp::UpdateScriptWindows() {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return;
    RunPendingScriptMenus();
    if (pendingPlay_ > 0 && e.State() == PlayState::Edit) EnterPlay();
    else if (pendingPlay_ < 0 && e.State() != PlayState::Edit) ExitPlay();
    pendingPlay_ = 0;

    // Change notifications for Selection.selectionChanged, OnHierarchyChange and OnProjectChange.
    size_t selHash = std::hash<std::string>()(selectedAsset_) ^ (size_t)selected_ * 31;
    for (ObjectId id : extraSelection_) selHash = selHash * 131 + id;
    size_t objects = e.GetScene().Objects().size();
    size_t assets = AssetDatabase::Get().All().size();
    int flags = (selHash != lastSelectionHash_ ? 1 : 0) | (objects != lastObjectCount_ || hierarchyDirty_ ? 2 : 0) | (assets != lastAssetCount_ ? 4 : 0);
    lastSelectionHash_ = selHash;
    lastObjectCount_ = objects;
    lastAssetCount_ = assets;
    hierarchyDirty_ = false;
    // Direct call: no JSON either way while no script windows are open (the reply then is empty).
    Json reply;
    if (!e.Scripts().EditorTick(flags, reply)) {   // older managed code
        Json tick = Json::object({{"cmd", "editorTick"}});
        if (flags & 1) tick["selectionChanged"] = true;
        if (flags & 2) tick["hierarchyChanged"] = true;
        if (flags & 4) tick["projectChanged"] = true;
        reply = e.Scripts().Call(tick);
    }
    scriptWindows_.clear();
    if (reply.is_object() && reply.contains("windows"))
        for (auto& w : reply["windows"]) {
            ScriptWindow sw;
            sw.id = w.value("id", 0);
            sw.title = w.value("title", std::string("Window"));
            sw.type = w.value("type", std::string());
            sw.index = w.value("index", 0);
            sw.minW = w.value("minW", 100.0f);
            sw.minH = w.value("minH", 100.0f);
            sw.focus = w.value("focus", false);
            if (w.contains("rect") && w["rect"].is_array() && w["rect"].size() == 4) {
                sw.hasRect = true;
                for (int i = 0; i < 4; ++i) sw.rect[i] = w["rect"][(size_t)i].get<float>();
            }
            scriptWindows_.push_back(sw);
        }
    // Panels of closed windows go away with them.
    for (auto it = scriptWindowPanels_.begin(); it != scriptWindowPanels_.end();)
        it = std::any_of(scriptWindows_.begin(), scriptWindows_.end(), [&](auto& w) { return w.id == it->first; }) ? std::next(it) : scriptWindowPanels_.erase(it);
    if (!guiReady_) return;

    for (auto& w : scriptWindows_) {
        std::string name = w.title + "###ew_" + w.type + "_" + std::to_string(w.index);
        const gui::Viewport* vp = gui::GetMainViewport();
        gui::SetNextWindowPos(Vec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + vp->WorkSize.y * 0.45f));
        gui::SetNextWindowSize(Vec2(std::max(w.minW, 440.0f), std::max(w.minH, 480.0f)));
        if (w.hasRect) {
            gui::SetNextWindowPos(Vec2(w.rect[0], w.rect[1]));
            gui::SetNextWindowSize(Vec2(w.rect[2], w.rect[3]));
        }
        if (w.focus) gui::SetNextWindowFocus();
        bool open = true;
        ScriptWindowRoot(w.id);   // every script window is a UI Toolkit panel
        auto panel = scriptWindowPanels_.find(w.id);
        bool visible = DockBegin(name.c_str(), &open);
        if (visible) {
            Vec2 pos = gui::GetWindowPos(), size = gui::GetWindowSize();
            Json cmd = Json::object({{"cmd", "windowGUI"}, {"id", w.id},
                                     {"rect", Json::array({pos.x, pos.y, size.x, size.y})},
                                     {"focused", gui::IsWindowFocused()}});
            // OnGUI builds UI Toolkit elements at the top of the root (above CreateGUI's content).
            scriptWindowCmd_ = cmd;
            g_passHovered = gui::IsWindowHovered();
            panel->second->Draw(name.c_str());
            scriptWindowCmd_ = Json();
        }
        gui::End();
        if (!open) e.Scripts().Call(Json::object({{"cmd", "windowClose"}, {"id", w.id}}));
    }

    if (progress_ >= 0) {   // EditorUtility.DisplayProgressBar
        const gui::Viewport* vp = gui::GetMainViewport();
        gui::SetNextWindowPos(Vec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f - 210, vp->WorkPos.y + vp->WorkSize.y * 0.5f - 35));
        gui::SetNextWindowSize(Vec2(420, 70.0f));
        gui::Begin("##scriptprogress", gui::WindowTopmost);
        ToolkitWindow("Progress", [this](UITKForm& f) { BuildScriptProgressUI(f); });
        gui::End();
    }
}

uitk::VisualElement* EditorApp::ScriptWindowRoot(int id) {
    Engine& e = Engine::Get();
    // Code reloads recreate the windows (and their managed callbacks): drop the old panels.
    if (scriptWindowPanelsGen_ != e.Scripts().CodeGeneration()) {
        scriptWindowPanels_.clear();
        scriptWindowPanelsGen_ = e.Scripts().CodeGeneration();
    }
    auto& host = scriptWindowPanels_[id];
    if (!host) {
        std::string title = "Script Window";
        for (auto& w : scriptWindows_) if (w.id == id) title = w.title;
        host = std::make_unique<UIToolkitHost>(renderer_, title);
        host->Root()->AddClass("ed-window");
        UIToolkitHost* hp = host.get();
        auto* gui = host->Root()->AddNew<ImmediateGui>([this, hp](ImmediateGui* self) {
            if (scriptWindowCmd_.is_null()) return;
            g_passFocused = hp->HasFocus() || scriptWindowCmd_.value("focused", false);
            RunToolkitGui(self, [this] {
                BeginGuiPass();
                Engine::Get().Scripts().Call(scriptWindowCmd_);
                EndGuiPass();
            });
        });
        gui->name = "imgui";
        gui->SetInlineStyle("padding: 4px 6px 0 6px; flex-shrink: 0");
    }
    return host->Root();
}

void EditorApp::DrawScriptWindowMenu() {
    if (scriptWindows_.empty()) return;
    menu::Separator();
    for (auto& w : scriptWindows_) {
        std::string label = w.title + "##ewm" + std::to_string(w.id);
        if (menu::MenuItem(label.c_str())) {
            std::string name = w.title + "###ew_" + w.type + "_" + std::to_string(w.index);
            FocusWindow(name);
        }
    }
}

void EditorApp::SaveScriptWindows() {
    Engine& e = Engine::Get();
    if (!hasProject_ || ephemeral_ || !e.Scripts().Ready()) return;
    Json r = e.Scripts().Call(Json::object({{"cmd", "windowState"}}));
    if (!r.is_object() || !r.contains("windows")) return;
    WriteTextFile(projectRoot_ / "Library" / "EditorWindows.json", r["windows"].dump(2));
}

void EditorApp::RestoreScriptWindows() {
    Engine& e = Engine::Get();
    if (ephemeral_ || !e.Scripts().Ready()) return;
    std::string text;
    if (!ReadTextFile(projectRoot_ / "Library" / "EditorWindows.json", text)) return;
    Json w = Json::parse(text, nullptr, false);
    if (w.is_array() && !w.empty()) e.Scripts().Call(Json::object({{"cmd", "windowRestore"}, {"windows", w}}));
}

void EditorApp::BeginScriptGuiPass() { BeginGuiPass(); }

// Runs `pass` (code that makes GUI passes: OnGUI, OnInspectorGUI, settings pages) so that it builds UI Toolkit
// elements in `into`.
void EditorApp::RunToolkitGui(uitk::VisualElement* into, const std::function<void()>& pass) {
    uitk::VisualElement* saved = imtk::g_into;
    imtk::g_into = into;
    pass();
    imtk::g_into = saved;
}
void EditorApp::EndScriptGuiPass() { EndGuiPass(); }

// ------------------------------------------------------------------ settings pages and shortcuts from scripts
void EditorApp::RefreshScriptExtras() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == scriptExtrasGen_) return;
    scriptExtrasGen_ = gen;
    scriptSettings_ = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "settingsProviders"}})) : Json::array();
    // [Shortcut] methods become commands of the shortcut manager ("Scripts/<id>").
    commands_.erase(std::remove_if(commands_.begin(), commands_.end(), [](const Command& c) { return c.id.rfind("Scripts/", 0) == 0; }),
                    commands_.end());
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "scriptShortcuts"}})) : Json();
    if (list.is_array())
        for (auto& s : list) {
            std::string id = s.value("id", std::string());
            AddCommand("Scripts/" + id, "Global", s.value("key", std::string()), [id] {
                Engine::Get().Scripts().Call(Json::object({{"cmd", "runShortcut"}, {"id", id}}));
            });
        }
}


// ------------------------------------------------------------------ custom tools
void EditorApp::RefreshCustomTools() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == customToolsGen_) return;
    customToolsGen_ = gen;
    customTools_.clear();
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "editorTools"}})) : Json();
    if (list.is_array())
        for (auto& t : list) customTools_.push_back({t.value("type", std::string()), t.value("name", std::string()), t.value("target", std::string())});
    if (tool_ == Tool::Custom) {
        bool still = false;
        for (auto& t : customTools_) if (t.type == customTool_) still = true;
        if (!still) tool_ = previousTool_;
    }
}

bool EditorApp::CustomToolAvailable(const CustomTool& t) {
    if (t.target.empty()) return true;
    for (GameObject* go : SelectedObjects())
        for (auto& c : go->Components()) {
            if (t.target == c->TypeName()) return true;
            if (auto* sc = dynamic_cast<ScriptComponent*>(c.get())) {
                size_t dot = sc->scriptType.rfind('.');
                if (sc->scriptType == t.target || (dot != std::string::npos && sc->scriptType.substr(dot + 1) == t.target)) return true;
            }
        }
    return false;
}

void EditorApp::SetCustomTool(const std::string& type) {
    if (type.empty()) { if (tool_ == Tool::Custom) tool_ = previousTool_; return; }
    if (tool_ != Tool::Custom) previousTool_ = tool_;
    tool_ = Tool::Custom;
    customTool_ = type;
}

// ------------------------------------------------------------------ scene view: gizmos and handles
void EditorApp::ApplyScriptChanges(const Json& changes) {
    Engine& e = Engine::Get();
    if (!changes.is_array()) return;
    for (auto& ch : changes) {
        ObjectId compId = ch.value("comp", 0u);
        auto* dst = dynamic_cast<ScriptComponent*>(e.GetScene().FindComponent(compId));
        if (!dst || !ch.contains("fields")) continue;
        for (auto& [name, value] : ch["fields"].items()) {
            dst->fields[name] = value;
            if (dst->managedHandle) e.Scripts().ApplyLiveField(*dst, name, value);
        }
        MarkChanged("Edit Script Field");
    }
}

void EditorApp::UpdateScriptGizmos() {
    Engine& e = Engine::Get();
    e.GizmoLines().clear();
    if (!e.Scripts().Ready() || !(showGizmos_ || gameGizmos_) || !gizmoCats_.scripts) return;
    int gen = e.Scripts().CodeGeneration();
    if (gen != gizmoTypesGen_) {
        gizmoTypesGen_ = gen;
        gizmoTypes_.clear();
        Json t = e.Scripts().Call(Json::object({{"cmd", "gizmoTypes"}}));
        if (t.is_array()) for (auto& n : t) gizmoTypes_.push_back(n.get<std::string>());
    }
    if (gizmoTypes_.empty()) return;
    Scene& scene = e.GetScene();
    Json items = Json::array();
    // Script components only (the scene's cached list), in scene order.
    for (ScriptComponent* sc : scene.View<ScriptComponent>()) {
        if (!sc->enabled || gizmoCats_.hiddenScripts.count(sc->scriptType)) continue;
        if (std::find(gizmoTypes_.begin(), gizmoTypes_.end(), sc->scriptType) == gizmoTypes_.end()) continue;
        GameObject* go = sc->gameObject;
        if (!go->ActiveInHierarchy() || !IsSceneVisible(*go)) continue;
        bool inSelection = false;
        for (Transform* t = go->transform; t && !inSelection; t = t->Parent()) inSelection = IsSelected(t->gameObject->id);
        items.push_back(Json::object({{"comp", sc->id}, {"go", go->id}, {"selected", IsSelected(go->id)},
                                      {"active", go->id == selected_}, {"inSelection", inSelection}}));
    }
    if (!items.empty()) e.Scripts().Call(Json::object({{"cmd", "drawGizmos"}, {"items", items}}));
}

// Editor.OnSceneGUI of the selected objects' scripts and SceneView.duringSceneGui. True when a handle or the
// scene GUI owns the mouse (the Scene view then skips picking).
bool EditorApp::DrawSceneHandles(UITKCanvas& view, const Vec2& imgMin, int w, int h, bool builtinHot) {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return false;
    UITKCanvas& io = view;
    g_scene.active = true;
    g_scene.viewProj = sceneView_ * sceneProj_;
    g_scene.camPos = cam_.position;
    g_scene.camFwd = cam_.Forward();
    g_scene.camRight = cam_.Right();
    g_scene.camUp = cam_.Up();
    g_scene.ortho = cam_.ortho;
    g_scene.min = imgMin;
    g_scene.size = Vec2((float)w, (float)h);
    g_scene.dl = &view;
    if (!g_scene.guiBox) {
        auto box = std::make_unique<uitk::VisualElement>();
        box->name = "scene-gui";
        box->SetInlineStyle("position: absolute; left: 110px; top: 8px; width: 270px; background-color: rgba(30, 31, 36, 0.9); "
                            "border-width: 1px; border-color: #232323; border-radius: 4px; padding: 4px");
        g_scene.guiBox = view.Host().Root()->Add(std::move(box));
    }
    g_scene.guiUsed = false;
    g_scene.canInteract = sceneHovered_ && cameraDrag_ == 0 && !builtinHot && !io.alt;
    g_scene.counter = 0;
    g_scene.guiHovered = false;
    g_scene.activeSeen = false;
    g_scene.dl->PushClipRect(imgMin, Vec2(imgMin.x + (float)w, imgMin.y + (float)h));

    Json comps = Json::array();
    for (GameObject* go : SelectedObjects())
        for (auto& c : go->Components())
            if (auto* sc = dynamic_cast<ScriptComponent*>(c.get()); sc && HasManagedInspector(sc->scriptType))
                comps.push_back(Json::object({{"comp", sc->id}, {"go", go->id}, {"type", sc->scriptType}, {"fields", sc->fields}}));
    // Nothing scripted draws in the Scene view (the last reply said so): skip the managed call, but ask again twice a
    // second and whenever the code or the selection's scripts change (a handler may subscribe at any time).
    bool customTool = tool_ == Tool::Custom && !customTool_.empty();
    int gen = e.Scripts().CodeGeneration();
    if (comps.empty() && !customTool && sceneGuiIdle_ && sceneGuiGen_ == gen && ++sceneGuiSkipped_ < 30) {
        g_scene.guiBox->SetStyle("display", "none");
        g_scene.dl->PopClipRect();
        g_scene.active = false;
        g_scene.hotId = g_scene.activeId = 0;
        return false;
    }
    sceneGuiSkipped_ = 0;
    sceneGuiGen_ = gen;
    int type = 7;   // Repaint
    if (sceneHovered_) {
        for (int b = 0; b < 3; ++b) if (io.Clicked(b)) type = 0;
        if (type == 7) for (int b = 0; b < 3; ++b) if (io.Released(b)) type = 1;
        if (type == 7 && io.Dragging(0)) type = 3;
        else if (type == 7 && (io.mouseDelta.x != 0 || io.mouseDelta.y != 0)) type = 2;
    }
    int button = io.Clicked(1) || io.Released(1) ? 1 : io.Clicked(2) || io.Released(2) ? 2 : 0;
    Vec3 pivot = cam_.Pivot();
    Json selection = Json::array();
    for (GameObject* go : SelectedObjects()) selection.push_back(go->id);
    Json cmd = Json::object({
        {"cmd", "sceneGUI"}, {"comps", comps}, {"tool", tool_ == Tool::Custom ? customTool_ : std::string()}, {"selection", selection},
        {"view", Json::array({cam_.position.x, cam_.position.y, cam_.position.z, g_scene.camFwd.x, g_scene.camFwd.y, g_scene.camFwd.z,
                              pivot.x, pivot.y, pivot.z, cam_.ortho ? 1 : 0})},
        {"event", Json::object({{"type", type}, {"mouse", Json::array({io.mouse.x - imgMin.x, io.mouse.y - imgMin.y})},
                                {"delta", Json::array({io.mouseDelta.x, io.mouseDelta.y})}, {"button", button},
                                {"shift", io.shift}, {"ctrl", io.ctrl}, {"alt", io.alt}})}});
    BeginGuiPass();
    Json r = e.Scripts().Call(cmd);
    if (g_scene.guiOpen) SceneOp(231, nullptr, nullptr, 0, nullptr);
    // The GUI box shows while the script draws into it; the pointer over it belongs to the box, not to the handles.
    g_scene.guiBox->SetStyle("display", g_scene.guiUsed ? "" : "none");
    if (g_scene.guiUsed) {
        uitk::Rect r = g_scene.guiBox->WorldBound();
        float sc = view.Host().Panel().scale;
        Vec2 o = view.Origin();
        g_scene.guiHovered = io.mouse.x >= o.x + r.x * sc && io.mouse.y >= o.y + r.y * sc && io.mouse.x < o.x + r.Right() * sc && io.mouse.y < o.y + r.Bottom() * sc;
    }
    EndGuiPass();
    g_scene.dl->PopClipRect();
    g_scene.active = false;

    if (g_scene.activeId != 0 && !g_scene.activeSeen) g_scene.activeId = 0;   // the handle is gone
    g_scene.hotId = g_scene.nextHot;
    g_scene.nextHot = 0;
    g_scene.nextHotDist = 1e9f;
    if (r.is_object()) ApplyScriptChanges(r.value("changes", Json::array()));
    sceneGuiIdle_ = r.is_object() && r.value("idle", false);
    bool used = r.is_object() && r.value("used", false);
    return used || g_scene.guiHovered || g_scene.hotId != 0 || g_scene.activeId != 0;
}

void EditorApp::DrawGizmoMenu() {
    bool changed = false;
    changed |= menu::Checkbox("Cameras", &gizmoCats_.cameras);
    changed |= menu::Checkbox("Lights", &gizmoCats_.lights);
    changed |= menu::Checkbox("Colliders", &gizmoCats_.colliders);
    changed |= menu::Checkbox("Audio", &gizmoCats_.audio);
    menu::Separator();
    changed |= menu::Checkbox("Scripts", &gizmoCats_.scripts);
    for (auto& t : gizmoTypes_) {
        bool on = !gizmoCats_.hiddenScripts.count(t);
        if (menu::MenuItem(("    " + t + "##gz").c_str(), nullptr, &on, gizmoCats_.scripts)) {
            if (on) gizmoCats_.hiddenScripts.erase(t);
            else gizmoCats_.hiddenScripts.insert(t);
            changed = true;
        }
    }
    if (gizmoTypes_.empty()) menu::Caption("    (no script gizmos)");
    if (changed) SaveGizmoSettings();
}

void EditorApp::LoadGizmoSettings() {
    gizmoCats_ = {};
    snap_ = {};
    sceneFx_ = {};
    layerHidden_ = layerLocked_ = 0;
    handleCenter_ = false;
    std::string text;
    if (!ReadTextFile(projectRoot_ / "Library" / "GizmoSettings.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return;
    gizmoCats_.cameras = j.value("cameras", true);
    gizmoCats_.lights = j.value("lights", true);
    gizmoCats_.colliders = j.value("colliders", true);
    gizmoCats_.audio = j.value("audio", true);
    gizmoCats_.scripts = j.value("scripts", true);
    if (j.contains("snap") && j["snap"].is_object()) {
        const Json& s = j["snap"];
        snap_.move = s.value("move", snap_.move);
        snap_.rotate = s.value("rotate", snap_.rotate);
        snap_.scale = s.value("scale", snap_.scale);
        snap_.grid = s.value("grid", snap_.grid);
        snap_.gridSize = s.value("gridSize", snap_.gridSize);
    }
    if (j.contains("hiddenScripts") && j["hiddenScripts"].is_array())
        for (auto& s : j["hiddenScripts"]) if (s.is_string()) gizmoCats_.hiddenScripts.insert(s.get<std::string>());
    if (j.contains("sceneFx") && j["sceneFx"].is_object()) {
        const Json& s = j["sceneFx"];
        sceneFx_.lighting = s.value("lighting", true);
        sceneFx_.skybox = s.value("skybox", true);
        sceneFx_.fog = s.value("fog", true);
        sceneFx_.post = s.value("post", false);
        sceneFx_.particles = s.value("particles", true);
    }
    layerHidden_ = j.value("layerHidden", 0u);
    layerLocked_ = j.value("layerLocked", 0u);
    handleCenter_ = j.value("handleCenter", false);
}

void EditorApp::SaveGizmoSettings() {
    if (ephemeral_) return;
    Json hidden = Json::array();
    for (auto& s : gizmoCats_.hiddenScripts) hidden.push_back(s);
    Json j = Json::object({{"cameras", gizmoCats_.cameras}, {"lights", gizmoCats_.lights}, {"colliders", gizmoCats_.colliders},
                           {"audio", gizmoCats_.audio}, {"scripts", gizmoCats_.scripts}, {"hiddenScripts", hidden},
                           {"snap", Json::object({{"move", snap_.move}, {"rotate", snap_.rotate}, {"scale", snap_.scale},
                                                  {"grid", snap_.grid}, {"gridSize", snap_.gridSize}})},
                           {"sceneFx", Json::object({{"lighting", sceneFx_.lighting}, {"skybox", sceneFx_.skybox}, {"fog", sceneFx_.fog},
                                                     {"post", sceneFx_.post}, {"particles", sceneFx_.particles}})},
                           {"layerHidden", layerHidden_}, {"layerLocked", layerLocked_}, {"handleCenter", handleCenter_}});
    WriteTextFile(projectRoot_ / "Library" / "GizmoSettings.json", j.dump(2));
}

// ------------------------------------------------------------------ custom inspectors
bool EditorApp::HasManagedInspector(const std::string& scriptType) {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen != managedInspectorGen_) { managedInspector_.clear(); managedInspectorGen_ = gen; }
    auto it = managedInspector_.find(scriptType);
    if (it != managedInspector_.end()) return it->second;
    Json r = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "inspectorInfo"}, {"type", scriptType}})) : Json();
    bool custom = r.is_object() && r.value("custom", false);
    managedInspector_[scriptType] = custom;
    return custom;
}

// [CustomEditor] / property drawers: the selected objects carrying the same script are edited together.
void EditorApp::DrawManagedInspector(ScriptComponent& sc) {
    Engine& e = Engine::Get();
    auto target = [](ScriptComponent& s) {
        return Json::object({{"comp", s.id}, {"go", s.gameObject ? s.gameObject->id : 0}, {"fields", s.fields}});
    };
    Json targets = Json::array({target(sc)});
    if (sc.gameObject && IsSelected(sc.gameObject->id))
        for (GameObject* go : SelectedObjects()) {
            if (go == sc.gameObject) continue;
            for (auto& c : go->Components())
                if (auto* other = dynamic_cast<ScriptComponent*>(c.get()); other && other->scriptType == sc.scriptType) {
                    targets.push_back(target(*other));
                    break;
                }
        }
    Json cmd = Json::object({{"cmd", "inspectorGUI"}, {"type", sc.scriptType}, {"targets", targets}});
    BeginGuiPass();
    Json r = e.Scripts().Call(cmd);
    if (r.is_object() && r.contains("multi") && !r.value("multi", true)) {   // editor without [CanEditMultipleObjects]
        cmd["targets"] = Json::array({target(sc)});
        r = e.Scripts().Call(cmd);
    }
    EndGuiPass();
    if (!r.is_object() || !r.contains("changes")) return;
    for (auto& ch : r["changes"]) {
        ObjectId compId = ch.value("comp", 0u);
        ScriptComponent* dst = nullptr;
        for (GameObject* go : e.GetScene().Objects())
            for (auto& c : go->Components())
                if (c->id == compId) dst = dynamic_cast<ScriptComponent*>(c.get());
        if (!dst) continue;
        for (auto& [name, value] : ch["fields"].items()) {
            dst->fields[name] = value;
            if (dst->managedHandle) e.Scripts().ApplyLiveField(*dst, name, value);
        }
        MarkChanged("Edit Script Field");
    }
}

// prism_editor --project <dir> --execute-method Namespace.Class.Method
// Exit code: the value passed to EditorApplication.Exit, else 0 (1 when the method is missing or throws).
int EditorApp::RunExecuteMethodBatch(const fs::path& project) {
    batch_ = true;
    if (project.empty() || !OpenProject(project)) {
        Log::Error("--execute-method requires --project <dir> pointing to a valid project");
        return 2;
    }
    Engine& e = Engine::Get();
    int code = 0;
    if (!e.ScriptsOk()) {
        Log::Error("Scripts have compile errors:\n{}", e.ScriptDiagnostics());
        code = 3;
    } else {
        Json r = e.Scripts().Call(Json::object({{"cmd", "executeMethod"}, {"method", executeMethod_}}));
        if (!r.is_object() || !r.value("ok", false)) {
            Log::Error("--execute-method {} failed: {}", executeMethod_, r.is_object() ? r.value("error", std::string("?")) : std::string("no reply"));
            code = 1;
        } else {
            // EditorApplication.delayCall / update work queued by the method.
            for (int i = 0; i < 3 && !exitRequested_; ++i) e.Scripts().Call(Json::object({{"cmd", "editorTick"}}));
            Log::Info("--execute-method {} finished", executeMethod_);
        }
        if (exitCode_ >= 0) code = exitCode_;
    }
    if (e.SceneDirty() && code == 0) Log::Info("The open scene has unsaved changes made by the method (not saved)");
    e.Shutdown();
    return code;
}

}  // namespace prism::editor
