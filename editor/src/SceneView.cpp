// Scene view (editor camera, picking, gizmos) and Game view.
#include "EditorApp.h"
#include "CanvasUITK.h"
#include "DockUITK.h"
#include "prism/Physics2D.h"
#include "prism/Picking.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

namespace {
const Color kAxisColors[3] = {{0.92f, 0.28f, 0.25f, 1}, {0.45f, 0.82f, 0.30f, 1}, {0.30f, 0.52f, 0.95f, 1}};
const Color kHighlight{1.0f, 0.9f, 0.25f, 1};
const Vec3 kUnit[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};

float DistPointSegment2D(Vec2 p, Vec2 a, Vec2 b) {
    Vec2 ab = b - a, ap = p - a;
    float len2 = ab.x * ab.x + ab.y * ab.y;
    float t = len2 > 1e-6f ? Clamp((ap.x * ab.x + ap.y * ab.y) / len2, 0.0f, 1.0f) : 0.0f;
    Vec2 c = a + ab * t;
    float dx = p.x - c.x, dy = p.y - c.y;
    return std::sqrt(dx * dx + dy * dy);
}

void PerpBasis(const Vec3& n, Vec3& u, Vec3& v) {
    Vec3 ref = std::fabs(n.y) > 0.9f ? Vec3{1, 0, 0} : Vec3{0, 1, 0};
    u = Normalize(Cross(n, ref));
    v = Normalize(Cross(n, u));
}
}  // namespace

float EditorApp::GizmoSize(const Vec3& pos) const {
    float dist = cam_.ortho ? cam_.pivotDistance : Length(pos - cam_.position);
    return std::max(dist * std::tan(cam_.fov * 0.5f * kDeg2Rad) * 0.38f, 0.01f);
}

Vec3 EditorApp::GizmoAxis(const GameObject& go, int axis) const {
    if (tool_ == Tool::Scale || localSpace_) return Normalize(go.transform->Rotation().Rotate(kUnit[axis]));
    return kUnit[axis];
}

GameObject* EditorApp::PickObject(const Ray& ray, const Mat4& view, float viewHeightPx) {
    (void)view;
    (void)viewHeightPx;
    Scene& scene = Engine::Get().GetScene();
    RaycastHit hit;
    GameObject* best = nullptr;
    float bestDist = 1e30f;
    pickIgnore_ = sceneHidden_;
    pickIgnore_.insert(scenePickLocked_.begin(), scenePickLocked_.end());
    if (Raycast(scene, ray, hit, 0.0f, &pickIgnore_)) {
        best = hit.object;
        bestDist = hit.distance;
    }
    // Cameras and lights have no mesh: pick them through a small sphere around their position.
    for (GameObject* go : scene.Objects()) {
        if (!go->GetComponent<Camera>() && !go->GetComponent<Light>()) continue;
        if (!go->ActiveInHierarchy() || !IsPickable(go->id)) continue;
        Vec3 p = go->transform->Position();
        float radius = std::max(Length(p - cam_.position) * 0.035f, 0.05f);
        Vec3 oc = p - ray.origin;
        float tca = Dot(oc, ray.dir);
        if (tca < 0) continue;
        float d2 = Dot(oc, oc) - tca * tca;
        if (d2 <= radius * radius && tca < bestDist) {
            best = go;
            bestDist = tca;
        }
    }
    return best;
}

// ------------------------------- gizmo ---------------------------------------
// Handles of the transform tools (FR-SV-02) with snapping (FR-SV-04):
//   Move: axis arrows + centre square (free move in the view plane; Ctrl+Shift = place on the surface under the mouse)
//   Rotate: axis rings · Scale: axis cubes + centre cube (uniform) · Transform: all of them · Rect: 2D rectangle
//   Ctrl = increment snapping (Snap settings), grid snapping moves to absolute grid positions, V = vertex snapping.
namespace {
enum HandleKind { kMove = 0, kRotate = 1, kScale = 2, kScaleAll = 3, kRect = 4, kRectMove = 5, kFree = 6, kVertex = 7 };

bool PointInQuad(Vec2 p, const Vec2 q[4]) {
    bool inside = false;
    for (int i = 0, j = 3; i < 4; j = i++) {
        if (((q[i].y > p.y) != (q[j].y > p.y)) && (p.x < (q[j].x - q[i].x) * (p.y - q[i].y) / (q[j].y - q[i].y) + q[i].x)) inside = !inside;
    }
    return inside;
}
}  // namespace

bool EditorApp::ToolHas(int kind) const {
    switch (tool_) {
        case Tool::Move: return kind == kMove || kind == kFree;
        case Tool::Rotate: return kind == kRotate;
        case Tool::Scale: return kind == kScale || kind == kScaleAll;
        case Tool::Transform: return kind == kMove || kind == kRotate || kind == kScale || kind == kScaleAll || kind == kFree;
        case Tool::Rect: return kind == kRect || kind == kRectMove;
        default: return false;
    }
}

// Rect tool frame: the plane of the two local axes facing the camera (local XY in 2D mode) and the selection's extent in it.
void EditorApp::RectFrame(GameObject& go, RectInfo& r) const {
    Quat rot = go.transform->Rotation();
    Vec3 ax[3] = {Normalize(rot.Rotate(kUnit[0])), Normalize(rot.Rotate(kUnit[1])), Normalize(rot.Rotate(kUnit[2]))};
    int n = 2;
    if (!cam_.mode2D) {
        float best = -1;
        for (int i = 0; i < 3; ++i) {
            float d = std::fabs(Dot(ax[i], cam_.Forward()));
            if (d > best) { best = d; n = i; }
        }
    }
    r.iu = n == 0 ? 1 : 0;
    r.iv = n == 2 ? 1 : 2;
    r.u = ax[r.iu];
    r.v = ax[r.iv];
    r.n = ax[n];
    r.origin = go.transform->Position();
    AABB b;
    if (GetHierarchyBounds(go, b)) {
        r.umin = r.vmin = 1e30f;
        r.umax = r.vmax = -1e30f;
        for (int i = 0; i < 8; ++i) {
            Vec3 c{(i & 1) ? b.max.x : b.min.x, (i & 2) ? b.max.y : b.min.y, (i & 4) ? b.max.z : b.min.z};
            float pu = Dot(c - r.origin, r.u), pv = Dot(c - r.origin, r.v);
            r.umin = std::min(r.umin, pu); r.umax = std::max(r.umax, pu);
            r.vmin = std::min(r.vmin, pv); r.vmax = std::max(r.vmax, pv);
        }
    } else {
        float h = GizmoSize(r.origin) * 0.5f;
        r.umin = r.vmin = -h;
        r.umax = r.vmax = h;
    }
    if (r.umax - r.umin < 1e-3f) { r.umin -= 0.05f; r.umax += 0.05f; }
    if (r.vmax - r.vmin < 1e-3f) { r.vmin -= 0.05f; r.vmax += 0.05f; }
}

// Nearest mesh vertex to the mouse (screen space) among visible objects; `only` limits the search to one object's hierarchy.
bool EditorApp::NearestVertex(GameObject* only, const Vec2& mouse, float maxPx, Vec3& out) {
    Scene& scene = Engine::Get().GetScene();
    auto& db = AssetDatabase::Get();
    Mat4 viewProj = sceneView_ * sceneProj_;
    float W = sceneImageSize_.x, H = sceneImageSize_.y, best = maxPx * maxPx;
    bool found = false;
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy() || IsSceneHidden(go->id)) continue;
        bool inSel = false;
        for (Transform* t = go->transform; t; t = t->Parent()) if (only ? t->gameObject == only : IsSelected(t->gameObject->id)) inSel = true;
        if (only ? !inSel : inSel) continue;   // vertex grab: the selection only; target: everything else
        auto* mr = go->GetComponent<MeshRenderer>();
        if (!mr || !mr->enabled) continue;
        auto mesh = db.LoadMesh(mr->mesh);
        if (!mesh) continue;
        const Mat4& w = go->transform->LocalToWorld();
        for (auto& vtx : mesh->vertices) {
            Vec3 p = w.TransformPoint(vtx.position);
            if (sceneView_.TransformPoint(p).z < 0.01f) continue;
            Vec3 nd = viewProj.Project(p);
            float sx = (nd.x * 0.5f + 0.5f) * W, sy = (0.5f - nd.y * 0.5f) * H;
            float d = (sx - mouse.x) * (sx - mouse.x) + (sy - mouse.y) * (sy - mouse.y);
            if (d < best) { best = d; out = p; found = true; }
        }
    }
    return found;
}

void EditorApp::UpdateGizmo(UITKCanvas& io, GameObject& go, const Ray& ray, const Mat4& view, float aspect, bool hovered) {
    Transform* t = go.transform;
    Vec3 pos = t->Position();
    float size = GizmoSize(pos);
    Mat4 viewProj = view * sceneProj_;
    float W = sceneImageSize_.x, H = sceneImageSize_.y;
    (void)aspect;
    Scene& scene = Engine::Get().GetScene();

    auto toScreen = [&](const Vec3& p) {
        Vec3 n = viewProj.Project(p);
        return Vec2{(n.x * 0.5f + 0.5f) * W, (1.0f - (n.y * 0.5f + 0.5f)) * H};
    };
    auto inFront = [&](const Vec3& p) { return view.TransformPoint(p).z > 0.01f; };
    auto dist2 = [](Vec2 a, Vec2 b) { return std::sqrt((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)); };
    Vec2 mouse{io.mouse.x - sceneImageMin_.x, io.mouse.y - sceneImageMin_.y};
    bool transformTool = tool_ == Tool::Transform;
    float ringR = transformTool ? size * 1.4f : size * 0.9f;
    float scaleAt = transformTool ? size * 0.55f : size;

    auto applyToGroup = [&](const Vec3& delta) {
        for (auto& gs : groupStart_) {
            if (gs.id == go.id) continue;
            if (GameObject* g = scene.Find(gs.id)) g->transform->SetPosition(gs.pos + delta);
        }
    };

    if (!gizmo_.dragging) {
        gizmo_.hoverAxis = -1;
        gizmo_.hoverKind = -1;
        gizmo_.vertexMarker = false;
        if (!hovered || cameraDrag_ != 0 || io.alt) return;

        // Vertex snapping: hold V, grab the selection's vertex nearest to the mouse.
        if (io.KeyHeld(uitk::Key::V) && (ToolHas(kMove) || ToolHas(kRectMove))) {
            Vec3 v;
            if (NearestVertex(&go, mouse, 60.0f, v)) {
                gizmo_.vertexMarker = true;
                gizmo_.vertexPos = v;
                gizmo_.hoverKind = kVertex;
                if (io.Clicked(0)) {
                    gizmo_.dragging = true;
                    gizmo_.activeKind = kVertex;
                    gizmo_.startPos = pos;
                    gizmo_.grabOffset = v - pos;
                    groupStart_.clear();
                    for (GameObject* g : SelectedObjects()) groupStart_.push_back({g->id, g->transform->Position(), g->transform->Rotation(), g->transform->localScale});
                }
            }
            return;
        }

        float best = 1e30f;
        auto consider = [&](int kind, int axis, float d, float limit) {
            if (d < limit && d < best) { best = d; gizmo_.hoverKind = kind; gizmo_.hoverAxis = axis; }
        };
        if (inFront(pos)) {
            Vec2 sp = toScreen(pos);
            if (ToolHas(kScaleAll)) consider(kScaleAll, 3, dist2(mouse, sp), 9.0f);
            else if (ToolHas(kFree)) consider(kFree, 3, std::max(std::fabs(mouse.x - sp.x), std::fabs(mouse.y - sp.y)), 7.0f);
        }
        for (int i = 0; i < 3 && tool_ != Tool::Rect; ++i) {
            Vec3 dir = GizmoAxis(go, i);
            if (ToolHas(kScale)) {
                Vec3 c = pos + dir * scaleAt;
                if (inFront(c)) {
                    if (transformTool) consider(kScale, i, dist2(mouse, toScreen(c)), 9.0f);
                    else if (inFront(pos)) consider(kScale, i, DistPointSegment2D(mouse, toScreen(pos), toScreen(c)), 10.0f);
                }
            }
            if (ToolHas(kMove)) {
                Vec3 a = pos + dir * (transformTool ? size * 0.7f : 0.0f), b = pos + dir * size * 1.18f;
                if (inFront(a) && inFront(b)) consider(kMove, i, DistPointSegment2D(mouse, toScreen(a), toScreen(b)) + (transformTool ? 0.5f : 0.0f), 10.0f);
            }
            if (ToolHas(kRotate)) {
                float tHit;
                if (RayPlane(ray, pos, dir, tHit)) {
                    float d = std::fabs(Length(ray.At(tHit) - pos) - ringR);
                    if (d < ringR * 0.1f) consider(kRotate, i, d / (ringR * 0.1f) * 9.0f + 1.0f, 10.0f);
                }
            }
        }
        if (tool_ == Tool::Rect) {
            RectInfo r;
            RectFrame(go, r);
            Vec2 q[4];
            const float cu[4] = {r.umin, r.umax, r.umax, r.umin}, cv[4] = {r.vmax, r.vmax, r.vmin, r.vmin};
            bool vis = true;
            for (int k = 0; k < 4; ++k) {
                Vec3 w = r.origin + r.u * cu[k] + r.v * cv[k];
                vis = vis && inFront(w);
                q[k] = toScreen(w);
            }
            if (vis) {
                const int hx[8] = {-1, 1, 1, -1, 0, 1, 0, -1}, hy[8] = {1, 1, -1, -1, 1, 0, -1, 0};
                for (int k = 0; k < 8; ++k) {
                    float uu = hx[k] < 0 ? r.umin : hx[k] > 0 ? r.umax : (r.umin + r.umax) * 0.5f;
                    float vv = hy[k] < 0 ? r.vmin : hy[k] > 0 ? r.vmax : (r.vmin + r.vmax) * 0.5f;
                    consider(kRect, k, dist2(mouse, toScreen(r.origin + r.u * uu + r.v * vv)), 9.0f);
                }
                if (gizmo_.hoverKind < 0 && PointInQuad(mouse, q)) { gizmo_.hoverKind = kRectMove; gizmo_.hoverAxis = 8; }
            }
        }

        if (gizmo_.hoverKind >= 0 && io.Clicked(0)) {
            int a = gizmo_.hoverAxis;
            gizmo_.activeAxis = a;
            gizmo_.activeKind = gizmo_.hoverKind;
            gizmo_.dragging = true;
            gizmo_.startPos = pos;
            gizmo_.startRot = t->Rotation();
            gizmo_.startScale = t->localScale;
            gizmo_.startMouse = mouse;
            groupStart_.clear();
            for (GameObject* g : SelectedObjects())
                groupStart_.push_back({g->id, g->transform->Position(), g->transform->Rotation(), g->transform->localScale});
            switch (gizmo_.activeKind) {
                case kRotate: {
                    gizmo_.axisDir = GizmoAxis(go, a);
                    float tHit;
                    if (RayPlane(ray, pos, gizmo_.axisDir, tHit)) gizmo_.refVec = Normalize(ray.At(tHit) - pos);
                    else gizmo_.refVec = Normalize(Cross(gizmo_.axisDir, Vec3{0, 1, 0}));
                    break;
                }
                case kMove:
                case kScale:
                    gizmo_.axisDir = GizmoAxis(go, a);
                    gizmo_.startParam = RayLineClosestParam(ray, pos, gizmo_.axisDir);
                    if (gizmo_.activeKind == kScale && transformTool) gizmo_.startParam = scaleAt;   // cube handles: scale by distance
                    break;
                case kFree: {
                    float tHit;
                    gizmo_.planeNormal = cam_.Forward();
                    gizmo_.planeStart = RayPlane(ray, pos, gizmo_.planeNormal, tHit) ? ray.At(tHit) : pos;
                    break;
                }
                case kRect:
                case kRectMove: {
                    RectFrame(go, gizmo_.rect);
                    float tHit;
                    gizmo_.planeNormal = gizmo_.rect.n;
                    gizmo_.planeStart = RayPlane(ray, pos, gizmo_.planeNormal, tHit) ? ray.At(tHit) : pos;
                    break;
                }
                default: break;
            }
        }
        return;
    }

    // ---- dragging
    if (!io.Down(0)) {
        gizmo_.dragging = false;
        gizmo_.activeAxis = -1;
        gizmo_.activeKind = -1;
        gizmo_.vertexMarker = false;
        return;
    }
    const bool inc = io.ctrl && !io.shift;
    auto snapGrid = [&](Vec3 p, int onlyAxis) {
        if (!snap_.grid || snap_.gridSize <= 0) return p;
        for (int i = 0; i < 3; ++i)
            if (onlyAxis < 0 || onlyAxis == i) p[i] = std::round(p[i] / snap_.gridSize) * snap_.gridSize;
        return p;
    };
    switch (gizmo_.activeKind) {
        case kMove: {
            float param = RayLineClosestParam(ray, gizmo_.startPos, gizmo_.axisDir);
            float delta = param - gizmo_.startParam;
            if (inc) delta = std::round(delta / snap_.move) * snap_.move;
            Vec3 np = gizmo_.startPos + gizmo_.axisDir * delta;
            if (!localSpace_ && snap_.grid) np = snapGrid(np, gizmo_.activeAxis);
            t->SetPosition(np);
            applyToGroup(np - gizmo_.startPos);
            MarkChanged("Move");
            break;
        }
        case kFree: {
            Vec3 np = gizmo_.startPos;
            if (io.ctrl && io.shift) {   // surface snapping
                std::unordered_set<ObjectId> ignore = sceneHidden_;
                for (auto& gs : groupStart_) {
                    if (GameObject* g = scene.Find(gs.id)) {
                        std::vector<Transform*> stack{g->transform};
                        while (!stack.empty()) {
                            Transform* tr = stack.back();
                            stack.pop_back();
                            ignore.insert(tr->gameObject->id);
                            for (Transform* c : tr->Children()) stack.push_back(c);
                        }
                    }
                }
                RaycastHit hit;
                if (Raycast(scene, ray, hit, 0.0f, &ignore)) np = hit.point;
            } else {
                float tHit;
                if (RayPlane(ray, gizmo_.startPos, gizmo_.planeNormal, tHit)) {
                    Vec3 d = ray.At(tHit) - gizmo_.planeStart;
                    if (inc) for (int i = 0; i < 3; ++i) d[i] = std::round(d[i] / snap_.move) * snap_.move;
                    np = snapGrid(gizmo_.startPos + d, -1);
                }
            }
            t->SetPosition(np);
            applyToGroup(np - gizmo_.startPos);
            MarkChanged("Move");
            break;
        }
        case kVertex: {
            Vec3 target;
            Vec2 m{io.mouse.x - sceneImageMin_.x, io.mouse.y - sceneImageMin_.y};
            bool ok = NearestVertex(nullptr, m, 14.0f, target);
            if (!ok) {
                std::unordered_set<ObjectId> ignore = sceneHidden_;
                for (auto& gs : groupStart_) ignore.insert(gs.id);
                RaycastHit hit;
                if (Raycast(scene, ray, hit, 0.0f, &ignore)) { target = hit.point; ok = true; }
            }
            if (ok) {
                Vec3 np = target - gizmo_.grabOffset;
                t->SetPosition(np);
                applyToGroup(np - gizmo_.startPos);
                gizmo_.vertexMarker = true;
                gizmo_.vertexPos = target;
                MarkChanged("Vertex Snap");
            }
            break;
        }
        case kRotate: {
            float tHit;
            if (!RayPlane(ray, gizmo_.startPos, gizmo_.axisDir, tHit)) break;
            Vec3 vec = Normalize(ray.At(tHit) - gizmo_.startPos);
            float ang = std::atan2(Dot(Cross(gizmo_.refVec, vec), gizmo_.axisDir), Dot(gizmo_.refVec, vec)) * kRad2Deg;
            if (inc) ang = std::round(ang / snap_.rotate) * snap_.rotate;
            Quat dq = Quat::AngleAxis(ang, gizmo_.axisDir);
            t->SetRotation(dq * gizmo_.startRot);
            for (auto& gs : groupStart_) {
                if (gs.id == go.id) continue;
                if (GameObject* g = scene.Find(gs.id)) {
                    g->transform->SetPosition(gizmo_.startPos + dq.Rotate(gs.pos - gizmo_.startPos));
                    g->transform->SetRotation(dq * gs.rot);
                }
            }
            MarkChanged("Rotate");
            break;
        }
        case kScale:
        case kScaleAll: {
            float factor;
            if (gizmo_.activeKind == kScaleAll) {
                factor = 1.0f + (mouse.x - gizmo_.startMouse.x - (mouse.y - gizmo_.startMouse.y)) / 120.0f;
            } else {
                float param = RayLineClosestParam(ray, gizmo_.startPos, gizmo_.axisDir);
                factor = std::fabs(gizmo_.startParam) > 1e-4f ? param / gizmo_.startParam : 1.0f;
            }
            factor = Clamp(factor, 0.01f, 100.0f);
            if (inc) factor = std::max(snap_.scale, std::round(factor / snap_.scale) * snap_.scale);
            auto scaled = [&](Vec3 s) {
                if (gizmo_.activeKind == kScaleAll) return s * factor;
                s[gizmo_.activeAxis] *= factor;
                return s;
            };
            t->localScale = scaled(gizmo_.startScale);
            t->MarkDirty();
            for (auto& gs : groupStart_) {
                if (gs.id == go.id) continue;
                if (GameObject* g = scene.Find(gs.id)) {
                    g->transform->localScale = scaled(gs.scale);
                    g->transform->MarkDirty();
                }
            }
            MarkChanged("Scale");
            break;
        }
        case kRect:
        case kRectMove: {
            float tHit;
            if (!RayPlane(ray, gizmo_.startPos, gizmo_.planeNormal, tHit)) break;
            const RectInfo& r = gizmo_.rect;
            Vec3 d = ray.At(tHit) - gizmo_.planeStart;
            float du = Dot(d, r.u), dv = Dot(d, r.v);
            if (inc) { du = std::round(du / snap_.move) * snap_.move; dv = std::round(dv / snap_.move) * snap_.move; }
            if (gizmo_.activeKind == kRectMove) {
                Vec3 np = snapGrid(gizmo_.startPos + r.u * du + r.v * dv, -1);
                t->SetPosition(np);
                applyToGroup(np - gizmo_.startPos);
                MarkChanged("Move");
                break;
            }
            const int hx[8] = {-1, 1, 1, -1, 0, 1, 0, -1}, hy[8] = {1, 1, -1, -1, 1, 0, -1, 0};
            int k = std::clamp(gizmo_.activeAxis, 0, 7);
            float umin = r.umin, umax = r.umax, vmin = r.vmin, vmax = r.vmax;
            if (hx[k] < 0) umin = std::min(r.umin + du, r.umax - 1e-3f);
            if (hx[k] > 0) umax = std::max(r.umax + du, r.umin + 1e-3f);
            if (hy[k] < 0) vmin = std::min(r.vmin + dv, r.vmax - 1e-3f);
            if (hy[k] > 0) vmax = std::max(r.vmax + dv, r.vmin + 1e-3f);
            float su = (umax - umin) / (r.umax - r.umin), sv = (vmax - vmin) / (r.vmax - r.vmin);
            if (io.shift && hx[k] != 0 && hy[k] != 0) {   // Shift on a corner keeps the proportions
                sv = su;
                float h = (r.vmax - r.vmin) * sv;
                if (hy[k] < 0) vmin = r.vmax - h; else vmax = r.vmin + h;
            }
            // The opposite edge stays put: the pivot moves with the scaled rectangle.
            float pu = umin - r.umin * su, pv = vmin - r.vmin * sv;
            Vec3 s = gizmo_.startScale;
            s[r.iu] *= su;
            s[r.iv] *= sv;
            t->localScale = s;
            t->SetPosition(gizmo_.startPos + r.u * pu + r.v * pv);
            t->MarkDirty();
            MarkChanged("Rect Transform");
            break;
        }
        default: break;
    }
}

// The transform tools' handles, drawn on the Scene view canvas as screen-space vector shapes (anti-aliased strokes,
// cones, caps), like Unity's Handles over the scene.
void EditorApp::DrawGizmo(UITKCanvas& dl, GameObject& go) {
    Vec3 pos = go.transform->Position();
    float size = GizmoSize(pos);
    const Vec3 camPos = cam_.position, camFwd = cam_.Forward(), camRight = cam_.Right(), camUp = cam_.Up();
    const Mat4 viewProj = sceneView_ * sceneProj_;
    const ImVec2 o = sceneImageMin_;
    const float W = sceneImageSize_.x, H = sceneImageSize_.y;
    bool transformTool = tool_ == Tool::Transform;
    auto depth = [&](const Vec3& p) { return Dot(p - camPos, camFwd); };
    auto proj = [&](const Vec3& p) {
        Vec3 n = viewProj.Project(p);
        return ImVec2(o.x + (n.x * 0.5f + 0.5f) * W, o.y + (0.5f - n.y * 0.5f) * H);
    };
    auto visible = [&](const Vec3& p) { return cam_.ortho || depth(p) > 0.02f; };
    auto col = [](const Color& c, float alpha = 1.0f) {
        auto b = [](float v) { return (int)std::clamp(v * 255.0f + 0.5f, 0.0f, 255.0f); };
        return IM_COL32(b(c.r), b(c.g), b(c.b), b(c.a * alpha));
    };
    // A world segment clipped to the near plane.
    auto seg = [&](Vec3 a, Vec3 b, ImU32 c, float th) {
        if (!cam_.ortho) {
            const float nearD = 0.02f;
            float da = depth(a), db = depth(b);
            if (da < nearD && db < nearD) return;
            if (da < nearD) a = a + (b - a) * ((nearD - da) / (db - da));
            else if (db < nearD) b = b + (a - b) * ((nearD - db) / (da - db));
        }
        dl.AddLine(proj(a), proj(b), c, th);
    };
    // Pixels covered by a world length at p (screen-parallel).
    auto px = [&](const Vec3& p, float len) {
        ImVec2 a = proj(p), b = proj(p + camRight * len);
        return std::sqrt((b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y));
    };
    auto hot = [&](int kind, int axis) {
        return (gizmo_.hoverKind == kind && gizmo_.hoverAxis == axis) || (gizmo_.activeKind == kind && gizmo_.activeAxis == axis);
    };
    // A cube cap: its projected silhouette faces, lit from the viewer.
    auto cube = [&](const Vec3& c, float h, const Color& colr) {
        if (!visible(c)) return;
        Vec3 ax[3] = {GizmoAxis(go, 0) * h, GizmoAxis(go, 1) * h, GizmoAxis(go, 2) * h};
        if (tool_ == Tool::Rect) { ax[0] = Vec3{h, 0, 0}; ax[1] = Vec3{0, h, 0}; ax[2] = Vec3{0, 0, h}; }
        for (int k = 0; k < 3; ++k) {
            Vec3 n = ax[k];
            float facing = Dot(Normalize(n), camFwd);
            if (std::fabs(facing) < 1e-3f) continue;
            if (facing > 0) n = n * -1.0f;   // the face towards the viewer
            const Vec3& a = ax[(k + 1) % 3];
            const Vec3& b = ax[(k + 2) % 3];
            Vec3 fc = c + n;
            float shade = 0.65f + 0.35f * std::fabs(facing);
            Color sc{colr.r * shade, colr.g * shade, colr.b * shade, colr.a};
            dl.AddQuadFilled(proj(fc - a - b), proj(fc + a - b), proj(fc + a + b), proj(fc - a + b), col(sc));
        }
    };
    // An arrow cone: tip at `tip`, pointing along `dir`.
    auto cone = [&](const Vec3& tip, const Vec3& dir, float len, float radius, ImU32 c) {
        Vec3 base = tip - dir * len;
        if (!visible(tip) || !visible(base)) return;
        ImVec2 t = proj(tip), b = proj(base);
        float r = px(base, radius);
        float dx = t.x - b.x, dy = t.y - b.y, l = std::sqrt(dx * dx + dy * dy);
        if (l < r * 0.6f) { dl.AddCircleFilled(b, r, c); return; }   // seen along the axis
        float nx = -dy / l * r, ny = dx / l * r;
        dl.AddTriangleFilled(t, ImVec2(b.x + nx, b.y + ny), ImVec2(b.x - nx, b.y - ny), c);
    };
    if (gizmo_.vertexMarker) cube(gizmo_.vertexPos, size * 0.03f, kHighlight);
    if (tool_ == Tool::Rect) {
        RectInfo r;
        RectFrame(go, r);
        Color c{0.95f, 0.95f, 0.98f, 1};
        Vec3 corners[4] = {r.origin + r.u * r.umin + r.v * r.vmax, r.origin + r.u * r.umax + r.v * r.vmax,
                           r.origin + r.u * r.umax + r.v * r.vmin, r.origin + r.u * r.umin + r.v * r.vmin};
        for (int k = 0; k < 4; ++k) seg(corners[k], corners[(k + 1) % 4], col(gizmo_.hoverKind == kRectMove ? kHighlight : c), 1.5f);
        const int hx[8] = {-1, 1, 1, -1, 0, 1, 0, -1}, hy[8] = {1, 1, -1, -1, 1, 0, -1, 0};
        for (int k = 0; k < 8; ++k) {
            float uu = hx[k] < 0 ? r.umin : hx[k] > 0 ? r.umax : (r.umin + r.umax) * 0.5f;
            float vv = hy[k] < 0 ? r.vmin : hy[k] > 0 ? r.vmax : (r.vmin + r.vmax) * 0.5f;
            Vec3 p = r.origin + r.u * uu + r.v * vv;
            if (!visible(p)) continue;
            ImVec2 sp = proj(p);
            dl.AddCircleFilled(sp, 4.5f, col(hot(kRect, k) ? kHighlight : Color{0.35f, 0.6f, 1.0f, 1}));
            dl.AddCircle(sp, 4.5f, IM_COL32(20, 20, 24, 200), 1.0f);
        }
        if (visible(pos)) dl.AddCircle(proj(pos), 4.0f, col(c), 1.5f);   // pivot
        return;
    }
    const float axisW = 2.5f;
    // Rotation rings first (the halves behind the pivot are dimmed), then axes and caps on top.
    for (int i = 0; i < 3 && ToolHas(kRotate); ++i) {
        Vec3 dir = GizmoAxis(go, i);
        ImU32 front = col(hot(kRotate, i) ? kHighlight : kAxisColors[i]);
        ImU32 back = col(hot(kRotate, i) ? kHighlight : kAxisColors[i], 0.28f);
        float rr = transformTool ? size * 1.4f : size * 0.9f;
        Vec3 u, v;
        PerpBasis(dir, u, v);
        const int segs = 72;
        Vec3 prev = pos + u * rr;
        for (int k = 1; k <= segs; ++k) {
            float a = (float)k / segs * 2.0f * kPi;
            Vec3 p = pos + u * (std::cos(a) * rr) + v * (std::sin(a) * rr);
            bool behind = Dot((prev + p) * 0.5f - pos, camFwd) > 0.0f && !cam_.ortho;
            seg(prev, p, behind ? back : front, behind ? 1.5f : axisW);
            prev = p;
        }
    }
    if (ToolHas(kRotate) && visible(pos))   // the view-aligned outline, like Unity's
        dl.AddCircle(proj(pos), px(pos, (transformTool ? size * 1.4f : size * 0.9f)) + 1.0f, IM_COL32(255, 255, 255, 50), 1.0f);
    // Axes drawn far to near, so the nearest one stays on top.
    int order[3] = {0, 1, 2};
    std::sort(order, order + 3, [&](int a, int b) { return depth(pos + GizmoAxis(go, a)) > depth(pos + GizmoAxis(go, b)); });
    for (int oi = 0; oi < 3; ++oi) {
        int i = order[oi];
        Vec3 dir = GizmoAxis(go, i);
        if (ToolHas(kMove)) {
            ImU32 c = col(hot(kMove, i) ? kHighlight : kAxisColors[i]);
            seg(pos, pos + dir * size, c, axisW);
            cone(pos + dir * size * 1.18f, dir, size * 0.22f, size * 0.07f, c);
        }
        if (ToolHas(kScale)) {
            Color c = hot(kScale, i) ? kHighlight : kAxisColors[i];
            float at = transformTool ? size * 0.55f : size;
            if (!transformTool) seg(pos, pos + dir * size, col(c), axisW);
            cube(pos + dir * at, size * (transformTool ? 0.045f : 0.06f), c);
        }
    }
    if (ToolHas(kScaleAll)) cube(pos, size * 0.05f, hot(kScaleAll, 3) ? kHighlight : Color{0.85f, 0.85f, 0.85f, 1});
    else if (ToolHas(kFree) && visible(pos)) {
        Vec3 u = camRight * (size * 0.05f), v = camUp * (size * 0.05f);
        ImU32 c = col(hot(kFree, 3) ? kHighlight : Color{0.85f, 0.85f, 0.85f, 1});
        dl.AddQuad(proj(pos - u - v), proj(pos + u - v), proj(pos + u + v), proj(pos - u + v), c, 1.5f);
    }
}

// ------------------------------ scene view -----------------------------------
// H: toggle Scene-view visibility of the selection.
void EditorApp::ToggleSelectionVisibility() {
    if (!selected_) return;
    bool hide = !IsSceneHidden(selected_);
    std::vector<ObjectId> ids = extraSelection_;
    ids.push_back(selected_);
    for (ObjectId id : ids)
        if (GameObject* go = Engine::Get().GetScene().Find(id)) SetSceneFlag(sceneHidden_, *go, hide, true);
    SaveSceneVisibility();
}

// ------------------------------- physics debugger (FR-PHY-04) ------------------------------
// Colliders of every object coloured by body state (static, dynamic awake / sleeping, kinematic, trigger) and contacts.
// Outlines of a 2D collider in the XY plane of its object (and joint anchors); returns false for other components.
static bool DrawCollider2D(Renderer& r, const Mat4& world, Vec3 lossyScale, Component* c, const Color& gc) {
    auto poly = [&](const std::vector<Vec2>& pts, bool closed) {
        for (size_t i = 0; i + 1 < pts.size() + (closed ? 1 : 0); ++i) {
            const Vec2& a = pts[i];
            const Vec2& b = pts[(i + 1) % pts.size()];
            r.DrawLine(world.TransformPoint({a.x, a.y, 0}), world.TransformPoint({b.x, b.y, 0}), gc, true);
        }
    };
    auto points = [](const Json& j, Vec2 off) {
        std::vector<Vec2> out;
        for (auto& p : j)
            if (p.is_array() && p.size() >= 2) out.push_back({p[0].get<float>() + off.x, p[1].get<float>() + off.y});
        return out;
    };
    // A capsule / circle outline built in local space (so it follows the object's rotation).
    auto stadium = [&](Vec2 center, float radius, float halfLen, bool vertical) {
        std::vector<Vec2> pts;
        const int n = 12;
        for (int end = 0; end < 2; ++end) {
            float base = vertical ? (end == 0 ? 0.0f : kPi) : (end == 0 ? -kPi * 0.5f : kPi * 0.5f);
            float sgn = end == 0 ? 1.0f : -1.0f;
            for (int i = 0; i <= n; ++i) {
                float a = base + kPi * i / n;
                Vec2 cap = vertical ? Vec2{center.x, center.y + sgn * halfLen} : Vec2{center.x + sgn * halfLen, center.y};
                pts.push_back({cap.x + std::cos(a) * radius, cap.y + std::sin(a) * radius});
            }
        }
        poly(pts, true);
    };
    if (auto* b = dynamic_cast<BoxCollider2D*>(c)) {
        Vec2 h{b->size.x * 0.5f + b->edgeRadius, b->size.y * 0.5f + b->edgeRadius}, o = b->offset;
        poly({{o.x - h.x, o.y - h.y}, {o.x + h.x, o.y - h.y}, {o.x + h.x, o.y + h.y}, {o.x - h.x, o.y + h.y}}, true);
    } else if (auto* ci = dynamic_cast<CircleCollider2D*>(c)) {
        // Box2D circles stay round: the largest of the X / Y scales sets the radius.
        float s = std::max(std::fabs(lossyScale.x), std::fabs(lossyScale.y));
        Vec3 center = world.TransformPoint({ci->offset.x, ci->offset.y, 0});
        Vec3 ax = Normalize(world.TransformDir({1, 0, 0})), ay = Normalize(world.TransformDir({0, 1, 0}));
        r.DrawCircle(center, ax, ay, ci->radius * s, gc, true, 32);
    } else if (auto* cp = dynamic_cast<CapsuleCollider2D*>(c)) {
        bool vertical = cp->direction == 0;
        float radius = (vertical ? cp->size.x : cp->size.y) * 0.5f;
        float halfLen = std::max((vertical ? cp->size.y : cp->size.x) * 0.5f - radius, 0.0f);
        stadium(cp->offset, radius, halfLen, vertical);
    } else if (auto* pc = dynamic_cast<PolygonCollider2D*>(c)) {
        poly(points(pc->points, pc->offset), true);
    } else if (auto* ec = dynamic_cast<EdgeCollider2D*>(c)) {
        poly(points(ec->points, ec->offset), false);
    } else if (auto* j = dynamic_cast<Joint2D*>(c)) {
        Vec3 a = world.TransformPoint({j->anchor.x, j->anchor.y, 0});
        r.DrawCircle(a, {1, 0, 0}, {0, 1, 0}, 0.08f, {1.0f, 0.75f, 0.2f, 1.0f}, true, 12);
        if (!j->autoConfigureConnectedAnchor && !j->connectedBody)
            r.DrawLine(a, {j->connectedAnchor.x, j->connectedAnchor.y, a.z}, {1.0f, 0.75f, 0.2f, 1.0f}, true);
    } else {
        return false;
    }
    return true;
}

void EditorApp::DrawColliderShapes(GameObject& go, const Color& gc) {
    const Mat4& world = go.transform->LocalToWorld();
    Vec3 ls = go.transform->LossyScale();
    auto capsule = [&](Vec3 center, float r, float halfCyl) {
        Vec3 top = center + Vec3{0, halfCyl, 0}, bot = center - Vec3{0, halfCyl, 0};
        for (const Vec3& p : {top, bot}) {
            renderer_.DrawCircle(p, {1, 0, 0}, {0, 0, 1}, r, gc, true, 24);
            renderer_.DrawCircle(p, {1, 0, 0}, {0, 1, 0}, r, gc, true, 24);
            renderer_.DrawCircle(p, {0, 0, 1}, {0, 1, 0}, r, gc, true, 24);
        }
        for (int i = 0; i < 4; ++i) {
            float a = (float)i / 4 * 2 * kPi;
            Vec3 off{std::cos(a) * r, 0, std::sin(a) * r};
            renderer_.DrawLine(top + off, bot + off, gc, true);
        }
    };
    for (auto& c : go.Components()) {
        if (auto* b = dynamic_cast<BoxCollider*>(c.get())) {
            renderer_.DrawBox(world, b->center, b->size * 0.5f, gc, true);
        } else if (auto* s = dynamic_cast<SphereCollider*>(c.get())) {
            Vec3 center = world.TransformPoint(s->center);
            float r = s->radius * std::max({std::fabs(ls.x), std::fabs(ls.y), std::fabs(ls.z)});
            renderer_.DrawCircle(center, {1, 0, 0}, {0, 1, 0}, r, gc, true, 32);
            renderer_.DrawCircle(center, {1, 0, 0}, {0, 0, 1}, r, gc, true, 32);
            renderer_.DrawCircle(center, {0, 1, 0}, {0, 0, 1}, r, gc, true, 32);
        } else if (auto* cp = dynamic_cast<CapsuleCollider*>(c.get())) {
            float r = cp->radius * std::max(std::fabs(ls.x), std::fabs(ls.z));
            capsule(world.TransformPoint(cp->center), r, std::max(cp->height * std::fabs(ls.y) * 0.5f - r, 0.0f));
        } else if (auto* cc = dynamic_cast<CharacterController*>(c.get())) {
            float r = cc->radius * std::max(std::fabs(ls.x), std::fabs(ls.z));
            capsule(world.TransformPoint(cc->center), r, std::max(cc->height * std::fabs(ls.y) * 0.5f - r, 0.0f));
        } else if (dynamic_cast<MeshCollider*>(c.get())) {
            AABB b;
            if (GetObjectBounds(go, b)) renderer_.DrawBox(b, gc, true);
        } else {
            DrawCollider2D(renderer_, world, ls, c.get(), gc);
        }
    }
}

void EditorApp::DrawPhysicsDebug() {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    std::vector<PhysicsWorld::DebugBody> bodies;
    std::vector<PhysicsWorld::DebugContact> contacts;
    e.Physics().DebugState(bodies, contacts);
    std::unordered_map<ObjectId, const PhysicsWorld::DebugBody*> byGo;
    for (auto& b : bodies) byGo[b.go] = &b;
    physDebugStats_ = {};
    if (physDebug_.colliders) {
        for (GameObject* go : scene.Objects()) {
            if (!go->ActiveInHierarchy() || IsSceneHidden(go->id)) continue;
            bool hasCollider = false;
            for (auto& c : go->Components())
                if (dynamic_cast<Collider*>(c.get()) || dynamic_cast<CharacterController*>(c.get())) hasCollider = true;
            if (!hasCollider) continue;
            if (physDebug_.selectedOnly && !IsSelected(go->id)) continue;
            Color col{0.55f, 0.6f, 0.55f, 0.8f};   // static
            auto it = byGo.find(go->id);
            bool trigger = false;
            for (auto& c : go->Components())
                if (auto* cl = dynamic_cast<Collider*>(c.get()); cl && cl->isTrigger) trigger = true;
            if (it != byGo.end()) {
                const auto& b = *it->second;
                if (b.sensor || trigger) col = {1.0f, 0.85f, 0.25f, 0.9f};
                else if (b.kinematic) col = {0.75f, 0.45f, 1.0f, 0.95f};
                else if (b.dynamic) col = b.awake ? Color{0.3f, 1.0f, 0.4f, 1} : Color{0.35f, 0.55f, 1.0f, 0.9f};
                if (b.dynamic && !b.kinematic) (b.awake ? physDebugStats_.awake : physDebugStats_.sleeping)++;
            } else if (trigger) {
                col = {1.0f, 0.85f, 0.25f, 0.9f};
            }
            ++physDebugStats_.colliders;
            DrawColliderShapes(*go, col);
        }
    }
    if (physDebug_.contacts) {
        Color cc{1.0f, 0.25f, 0.2f, 1};
        for (auto& c : contacts) {
            float s = std::max(GizmoSize(c.point) * 0.03f, 0.02f);
            renderer_.DrawLine(c.point - Vec3{s, 0, 0}, c.point + Vec3{s, 0, 0}, cc, false);
            renderer_.DrawLine(c.point - Vec3{0, s, 0}, c.point + Vec3{0, s, 0}, cc, false);
            renderer_.DrawLine(c.point - Vec3{0, 0, s}, c.point + Vec3{0, 0, s}, cc, false);
            renderer_.DrawLine(c.point, c.point + c.normal * (s * 8), {1.0f, 0.6f, 0.2f, 1}, false);
        }
        physDebugStats_.contacts = (int)contacts.size();
    }
}

void EditorApp::DrawPhysicsDebugger() {
    ImGui::SetNextWindowSize(ImVec2(300, 260), ImGuiCond_FirstUseEver);
    if (!DockBegin("Physics Debugger", &showPhysicsDebugger_)) { ImGui::End(); return; }
    if (ToolkitWindow("Physics Debugger", [this](UITKForm& f) { BuildPhysicsDebuggerUI(f); })) { ImGui::End(); return; }
    ImGui::Checkbox("Show colliders", &physDebug_.colliders);
    ImGui::Checkbox("Show contacts", &physDebug_.contacts);
    ImGui::Checkbox("Selected objects only", &physDebug_.selectedOnly);
    ImGui::Separator();
    auto legend = [](ImVec4 c, const char* t) { ImGui::ColorButton(t, c, ImGuiColorEditFlags_NoTooltip, ImVec2(12, 12)); ImGui::SameLine(); ImGui::TextUnformatted(t); };
    legend({0.55f, 0.6f, 0.55f, 1}, "Static");
    legend({0.3f, 1.0f, 0.4f, 1}, "Dynamic, awake");
    legend({0.35f, 0.55f, 1.0f, 1}, "Dynamic, sleeping");
    legend({0.75f, 0.45f, 1.0f, 1}, "Kinematic");
    legend({1.0f, 0.85f, 0.25f, 1}, "Trigger");
    legend({1.0f, 0.25f, 0.2f, 1}, "Contact point / normal");
    ImGui::Separator();
    ImGui::Text("Colliders %d   awake %d   sleeping %d   contacts %d", physDebugStats_.colliders, physDebugStats_.awake,
                physDebugStats_.sleeping, physDebugStats_.contacts);
    if (Engine::Get().State() == PlayState::Edit) ImGui::TextDisabled("Body states and contacts appear in Play mode.");
    ImGui::End();
}

void EditorApp::DrawSnapMenu() {
    bool changed = false;
    changed |= ImGui::Checkbox("Grid snapping", &snap_.grid);
    ImGui::SetNextItemWidth(120);
    changed |= ImGui::DragFloat("Grid size", &snap_.gridSize, 0.05f, 0.01f, 100.0f, "%.2f");
    ImGui::Separator();
    ImGui::TextDisabled("Increments (hold Ctrl)");
    ImGui::SetNextItemWidth(120);
    changed |= ImGui::DragFloat("Move", &snap_.move, 0.05f, 0.01f, 100.0f, "%.2f");
    ImGui::SetNextItemWidth(120);
    changed |= ImGui::DragFloat("Rotate", &snap_.rotate, 0.5f, 0.1f, 180.0f, "%.1f deg");
    ImGui::SetNextItemWidth(120);
    changed |= ImGui::DragFloat("Scale", &snap_.scale, 0.01f, 0.01f, 10.0f, "%.2f");
    ImGui::Separator();
    ImGui::TextDisabled("V + drag: vertex snapping\nCtrl+Shift + drag the centre: surface snapping");
    snap_.gridSize = std::max(snap_.gridSize, 0.01f);
    snap_.move = std::max(snap_.move, 0.01f);
    snap_.rotate = std::max(snap_.rotate, 0.1f);
    snap_.scale = std::max(snap_.scale, 0.01f);
    if (changed) SaveGizmoSettings();
}

void EditorApp::DrawSceneView() {
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    bool open = DockBegin("Scene", &showScene_);
    ImGui::PopStyleVar();
    if (!open) { ImGui::End(); sceneHovered_ = sceneFocused_ = false; return; }
    SyncSceneVisibility();
    DrawStageBar();

    // Options row: a UI Toolkit strip (the IMGUI row when toolkit windows are off); its menus stay ImGui popups.
    if (uitkWindowsEnabled_) {
        ToolkitWindow("Scene Toolbar", [this](UITKForm& f) { BuildSceneToolbarUI(f); }, nullptr, 28);
        if (snapMenuRequest_) { OpenSnapPopup(ImGui::GetIO().MousePos); snapMenuRequest_ = false; }
        if (!scenePopup_.empty()) { ImGui::OpenPopup(scenePopup_.c_str()); scenePopup_.clear(); }
        if (ImGui::BeginPopup("##gizmomenu")) { DrawGizmoMenu(); ImGui::EndPopup(); }
        if (ImGui::BeginPopup("##snapmenu")) { DrawSnapMenu(); ImGui::EndPopup(); }
        if (ImGui::BeginPopup("##overlaymenu")) { DrawOverlayMenu(); ImGui::EndPopup(); }
    } else {
        // Compact options row.
        ImGui::SetCursorPos(ImVec2(6, ImGui::GetCursorPosY() + 4));   // below the dock tab bar
        ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(5, 2));
        static const char* kDrawModes[] = {"Shaded", "Wireframe", "Shaded Wireframe", "Unlit", "Lighting Only", "Normals", "UV Checker", "Overdraw", "Mipmaps"};
        ImGui::SetNextItemWidth(130);
        if (ImGui::BeginCombo("##drawmode", kDrawModes[std::clamp(drawMode_, 0, 8)])) {
            for (int m = 0; m < 9; ++m) {
                if (m == 3 || m == 5) ImGui::Separator();
                if (ImGui::Selectable(kDrawModes[m], m == drawMode_)) drawMode_ = m;
            }
            ImGui::EndCombo();
        }
        ImGui::SameLine();
        ImGui::Checkbox("Grid", &showGrid_);
        ImGui::SameLine();
        ImGui::Checkbox("Gizmos", &showGizmos_);
        ImGui::SameLine(0, 2);
        if (ImGui::ArrowButton("##gizmocats", ImGuiDir_Down)) ImGui::OpenPopup("##gizmomenu");
        if (ImGui::BeginPopup("##gizmomenu")) { DrawGizmoMenu(); ImGui::EndPopup(); }
        ImGui::SameLine();
        if (ImGui::Button(snap_.grid ? "Snap: Grid" : "Snap") || snapMenuRequest_) { ImGui::OpenPopup("##snapmenu"); snapMenuRequest_ = false; }
        if (ImGui::BeginPopup("##snapmenu")) { DrawSnapMenu(); ImGui::EndPopup(); }
        ImGui::SameLine();
        if (ImGui::Button("Overlays")) ImGui::OpenPopup("##overlaymenu");
        if (ImGui::BeginPopup("##overlaymenu")) { DrawOverlayMenu(); ImGui::EndPopup(); }
        ImGui::SameLine();
        bool mode2D = cam_.mode2D;
        if (ImGui::Checkbox("2D", &mode2D)) {
            cam_.mode2D = mode2D;
            viewAnim_ = false;
            if (mode2D) {
                cam_.ortho3D = cam_.ortho;
                cam_.ortho = true;
                cam_.yaw = 0;
                cam_.pitch = 0;
            } else {
                cam_.ortho = cam_.ortho3D;
            }
        }
        ImGui::SameLine();
        ImGui::SetNextItemWidth(70);
        ImGui::DragFloat("FOV", &cam_.fov, 0.5f, 20, 110, "%.0f");
        ImGui::PopStyleVar();
    }

    ImVec2 pos = ImGui::GetCursorScreenPos();
    ImVec2 avail = ImGui::GetContentRegionAvail();
    if (avail.x < 8 || avail.y < 8) { ImGui::End(); return; }
    int w = (int)avail.x, h = (int)avail.y;
    if (!sceneRT_) sceneRT_ = renderer_.CreateRenderTarget(w, h);
    else renderer_.ResizeRenderTarget(*sceneRT_, w, h);
    sceneSize_ = ImVec2((float)w, (float)h);
    sceneImageSize_ = {(float)w, (float)h};

    sceneImageMin_ = pos;
    sceneFocused_ = ImGui::IsWindowFocused();
    ImGuiIO& io = ImGui::GetIO();
    float dt = io.DeltaTime;
    float aspect = (float)w / (float)h;
    // The view is a UI Toolkit canvas: the rendered image, camera navigation, picking and box selection, the
    // transform gizmo, script Handles, orientation gizmo and labels. The overlays are drawn over it afterwards.
    static UITKCanvas* view = new UITKCanvas("Scene View");
    view->Draw(renderer_, "##sceneview", ImVec2((float)w, (float)h), [&](UITKCanvas& dl) {
    dl.AddImage(sceneRT_->srv.Get(), pos, ImVec2(pos.x + (float)w, pos.y + (float)h));
    if (uitkWindowsEnabled_) UpdateSceneOverlaysUITK(dl);   // overlay panels: elements over the view
    sceneHovered_ = dl.hovered;

    // Asset drop onto the viewport: prefab / mesh creates an object at the origin.
    if (const Json& drop = dl.Dropped(); drop.is_object() && drop.value("type", std::string()) == "asset") {
        std::string path = drop.value("path", std::string());
        auto& db = AssetDatabase::Get();
        const AssetRecord* r = db.FindByPath(path);
        Engine& e = Engine::Get();
        if (r && (r->type == AssetType::Prefab || r->type == AssetType::Model)) {
            InstantiatePrefabAsset(path, nullptr);
        } else if (r && r->type == AssetType::Mesh) {
            GameObject* go = e.GetScene().Create(fs::path(path).stem().string());
            auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
            mr->mesh = r->guid.ToString();
            Select(go->id);
            MarkChanged("Create Object");
        }
    }


    // ---- camera control -------------------------------------------------------
    if (sceneHovered_ && cameraDrag_ == 0 && !gizmo_.dragging) {
        if (dl.Clicked(1)) cameraDrag_ = 1;
        else if (dl.Clicked(2)) cameraDrag_ = 2;
        else if (dl.Clicked(0) && dl.alt) cameraDrag_ = 3;
    }
    if (cameraDrag_ != 0) viewAnim_ = false;   // manual navigation cancels a view alignment
    if (cameraDrag_ != 0) {
        int btn = cameraDrag_ == 1 ? 1 : cameraDrag_ == 2 ? 2 : 0;
        if (!dl.Down(btn)) {
            cameraDrag_ = 0;
        } else {
            ImVec2 d = dl.mouseDelta;
            if (cameraDrag_ == 1) {
                cam_.yaw += d.x * 0.15f;
                cam_.pitch = Clamp(cam_.pitch + d.y * 0.15f, -89.0f, 89.0f);
                float speed = camSpeed_ * (dl.shift ? 3.0f : 1.0f) * dt;
                Vec3 move{0, 0, 0};
                if (dl.KeyHeld(uitk::Key::W)) move += cam_.Forward();
                if (dl.KeyHeld(uitk::Key::S)) move -= cam_.Forward();
                if (dl.KeyHeld(uitk::Key::D)) move += cam_.Right();
                if (dl.KeyHeld(uitk::Key::A)) move -= cam_.Right();
                if (dl.KeyHeld(uitk::Key::E)) move += Vec3{0, 1, 0};
                if (dl.KeyHeld(uitk::Key::Q)) move -= Vec3{0, 1, 0};
                cam_.position += move * speed;
            } else if (cameraDrag_ == 2) {
                float k = std::max(cam_.pivotDistance, 0.5f) * 0.0016f;
                cam_.position += cam_.Right() * (-d.x * k) + cam_.Up() * (d.y * k);
            } else if (cameraDrag_ == 3) {
                Vec3 pivot = cam_.Pivot();
                cam_.yaw += d.x * 0.25f;
                cam_.pitch = Clamp(cam_.pitch + d.y * 0.25f, -89.0f, 89.0f);
                cam_.position = pivot - cam_.Forward() * cam_.pivotDistance;
            }
        }
    }
    if (sceneHovered_ && dl.wheel != 0 && cameraDrag_ == 0) {
        float step = dl.wheel * cam_.pivotDistance * 0.12f;
        cam_.position += cam_.Forward() * step;
        cam_.pivotDistance = std::max(0.3f, cam_.pivotDistance - step);
    }

    // Tool and view keys (Q W E R X F H) are "Scene View" commands of the shortcut manager.

    // ---- matrices, picking, gizmo ----------------------------------------------------
    if (viewAnim_) {
        Vec3 pivot = cam_.Pivot();
        viewAnimT_ = std::min(1.0f, viewAnimT_ + dt / 0.25f);
        float t = viewAnimT_ * viewAnimT_ * (3.0f - 2.0f * viewAnimT_);
        cam_.yaw = viewFromYaw_ + (viewToYaw_ - viewFromYaw_) * t;
        cam_.pitch = viewFromPitch_ + (viewToPitch_ - viewFromPitch_) * t;
        cam_.position = pivot - cam_.Forward() * cam_.pivotDistance;
        if (viewAnimT_ >= 1.0f) viewAnim_ = false;
    }
    if (cam_.mode2D) {
        // 2D mode looks straight along +Z; panning moves in the XY plane.
        cam_.yaw = 0;
        cam_.pitch = 0;
        cam_.position.z = -50.0f;
    }
    sceneView_ = cam_.View();
    sceneProj_ = cam_.Projection(aspect);
    Vec2 mouse{dl.mouse.x - pos.x, dl.mouse.y - pos.y};
    float nx = mouse.x / (float)w * 2.0f - 1.0f, ny = 1.0f - mouse.y / (float)h * 2.0f;
    Ray ray = ScreenRay(sceneView_, sceneProj_, nx, ny);

    GameObject* sel = SelectedObject();
    bool gizmoHot = false;
    bool sculpting = false;
    if (terrainSculpt_ && sel && sel->GetComponent<Terrain>() && sceneHovered_ && cameraDrag_ == 0 && !dl.alt &&
        Engine::Get().State() == PlayState::Edit) {
        Terrain* tr = sel->GetComponent<Terrain>();
        RaycastHit th;
        if (Raycast(Engine::Get().GetScene(), ray, th) && th.object == sel) {
            Vec3 local = sel->transform->LocalToWorld().Inverse().TransformPoint(th.point);
            Color ring = dl.shift && terrainMode_ == 0 ? Color{1.0f, 0.4f, 0.3f, 1} : Color{0.4f, 0.9f, 1.0f, 1};
            renderer_.DrawCircle(th.point + Vec3{0, 0.05f, 0}, {1, 0, 0}, {0, 0, 1}, terrainRadius_, ring, false, 48);
            sculpting = true;
            if (dl.Down(0)) {
                if (!terrainStroke_) {
                    terrainStroke_ = true;
                    terrainFlattenTarget_ = local.y;
                }
                float dir = (dl.shift && terrainMode_ == 0) ? -1.0f : 1.0f;
                float amount = terrainMode_ == 0 ? terrainStrength_ * deltaTime_ * dir : std::min(1.0f, terrainStrength_ * deltaTime_ * 0.5f);
                tr->Brush(local.x, local.z, terrainRadius_, amount, terrainMode_, terrainFlattenTarget_);
                MarkChanged("Sculpt Terrain");
            } else {
                terrainStroke_ = false;
            }
        }
    }
    if (!dl.Down(0)) terrainStroke_ = false;
    if (!sculpting && TilemapSceneTool(ray)) sculpting = true;   // tile painting owns the mouse
    if (sculpting) gizmoHot = true;
    if (sel && tool_ != Tool::Hand && tool_ != Tool::Custom && showGizmos_ && !sculpting) {
        UpdateGizmo(dl, *sel, ray, sceneView_, aspect, sceneHovered_);
        gizmoHot = gizmo_.hoverAxis >= 0 || gizmo_.dragging;
    } else {
        gizmo_.hoverAxis = -1;
        gizmo_.dragging = false;
        gizmo_.activeAxis = -1;
    }

    GameObject* iconHit = showGizmos_ ? DrawSceneIcons(dl, !gizmoHot) : nullptr;
    if (sel && showGizmos_ && tool_ != Tool::Hand) DrawGizmo(dl, *sel);
    if (showGizmos_ && DrawSceneHandles(dl, pos, w, h, gizmoHot)) gizmoHot = true;   // Editor.OnSceneGUI / Handles
    if (!cam_.mode2D && DrawOrientationGizmo(dl, pos, (float)w)) gizmoHot = true;
    // Click selects on release; dragging from empty space draws a selection rectangle.
    if (sceneHovered_ && dl.Clicked(0) && !dl.alt && cameraDrag_ == 0 && !gizmoHot) {
        boxArmed_ = true;
        boxActive_ = false;
        boxStart_ = dl.mouse;
    }
    if (boxArmed_) {
        if (cameraDrag_ != 0 || gizmo_.dragging) {
            boxArmed_ = boxActive_ = false;
        } else if (dl.Down(0)) {
            float dx = dl.mouse.x - boxStart_.x, dy = dl.mouse.y - boxStart_.y;
            if (!boxActive_ && dx * dx + dy * dy > 25.0f) boxActive_ = true;
            if (boxActive_) {
                ImVec2 a(std::min(boxStart_.x, dl.mouse.x), std::min(boxStart_.y, dl.mouse.y));
                ImVec2 b(std::max(boxStart_.x, dl.mouse.x), std::max(boxStart_.y, dl.mouse.y));
                dl.PushClipRect(pos, ImVec2(pos.x + (float)w, pos.y + (float)h));
                dl.AddRectFilled(a, b, IM_COL32(90, 140, 230, 40));
                dl.AddRect(a, b, IM_COL32(120, 170, 255, 200));
                dl.PopClipRect();
            }
        } else {
            if (boxActive_) {
                BoxSelect(boxStart_, dl.mouse, pos, ImVec2((float)w, (float)h), dl.shift || dl.ctrl);
            } else {
                GameObject* hit = iconHit ? iconHit : PickObject(ray, sceneView_, (float)h);   // icons win over geometry
                if (dl.ctrl && hit) ToggleSelect(hit->id);
                else if (dl.shift && hit) { if (!IsSelected(hit->id)) extraSelection_.push_back(hit->id); }
                else Select(hit ? hit->id : 0);
            }
            boxArmed_ = boxActive_ = false;
        }
    }


    // Stats label (the Statistics overlay shows more).
    bool statsOverlay = false;
    for (auto& o : overlays_) if (o.id == "stats" && o.visible) statsOverlay = true;
    if (!statsOverlay) {
        const RendererStats& s = renderer_.Stats();
        std::string txt = std::format("{} draw calls   {} tris   {} lights", s.drawCalls, s.triangles, s.lights);
        ImVec2 ts = dl.CalcTextSize(txt);
        dl.AddText(ImVec2(pos.x + (float)w - ts.x - 8, pos.y + 6), IM_COL32(220, 220, 225, 170), txt);
    }
    });
    if (!uitkWindowsEnabled_) DrawSceneOverlays(pos, ImVec2((float)w, (float)h));
    ImGui::End();
}

// Scene icons of cameras, lights and audio sources: flat screen-space symbols on the Scene view canvas (like
// Unity's gizmo icons); clicking one selects its object. Returns the object under the mouse.
GameObject* EditorApp::DrawSceneIcons(UITKCanvas& dl, bool pickable) {
    Scene& scene = Engine::Get().GetScene();
    const Mat4 viewProj = sceneView_ * sceneProj_;
    const ImVec2 o = sceneImageMin_;
    const float W = sceneImageSize_.x, H = sceneImageSize_.y;
    const Vec3 camPos = cam_.position, camFwd = cam_.Forward();
    struct Icon { GameObject* go; ImVec2 p; float depth; int kind; bool selected; Color tint; };
    std::vector<Icon> icons;
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy() || IsSceneHidden(go->id)) continue;
        Vec3 p = go->transform->Position();
        float depth = Dot(p - camPos, camFwd);
        if (!cam_.ortho && depth < 0.05f) continue;
        Vec3 n = viewProj.Project(p);
        ImVec2 sp(o.x + (n.x * 0.5f + 0.5f) * W, o.y + (0.5f - n.y * 0.5f) * H);
        if (sp.x < o.x - 20 || sp.y < o.y - 20 || sp.x > o.x + W + 20 || sp.y > o.y + H + 20) continue;
        bool sel = IsSelected(go->id);
        if (auto* cam = go->GetComponent<Camera>(); cam && gizmoCats_.cameras) icons.push_back({go, sp, depth, 0, sel, {0.75f, 0.82f, 0.95f, 1}});
        else if (auto* l = go->GetComponent<Light>(); l && gizmoCats_.lights) {
            Color c = l->color;
            icons.push_back({go, sp, depth, l->type == (int)LightType::Point ? 2 : l->type == (int)LightType::Spot ? 3 : 1, sel,
                             {0.55f + c.r * 0.45f, 0.55f + c.g * 0.45f, 0.45f + c.b * 0.35f, 1}});
        } else if (gizmoCats_.audio && (go->GetComponent<AudioSource>() || go->GetComponent<AudioReverbZone>()))
            icons.push_back({go, sp, depth, 4, sel, {0.6f, 0.78f, 1.0f, 1}});
    }
    std::sort(icons.begin(), icons.end(), [](const Icon& a, const Icon& b) { return a.depth > b.depth; });   // far first
    GameObject* hover = nullptr;
    if (pickable && dl.hovered && cameraDrag_ == 0)
        for (auto it = icons.rbegin(); it != icons.rend(); ++it)
            if (std::fabs(dl.mouse.x - it->p.x) <= 12 && std::fabs(dl.mouse.y - it->p.y) <= 12) { hover = it->go; break; }
    auto col = [](const Color& c, float a = 1.0f) {
        auto b = [](float v) { return (int)std::clamp(v * 255.0f + 0.5f, 0.0f, 255.0f); };
        return IM_COL32(b(c.r), b(c.g), b(c.b), b(c.a * a));
    };
    for (const Icon& ic : icons) {
        bool hot = ic.go == hover;
        // Far icons fade a little.
        float fade = cam_.ortho ? 1.0f : std::clamp(1.15f - ic.depth / 80.0f, 0.45f, 1.0f);
        Color base = ic.selected ? Color{1.0f, 0.86f, 0.35f, 1} : ic.tint;
        ImU32 fg = col(base, fade), bg = IM_COL32(24, 25, 30, (int)(170 * fade)), edge = hot ? IM_COL32(255, 255, 255, 230) : IM_COL32(10, 10, 12, (int)(200 * fade));
        ImVec2 c = ic.p;
        dl.AddCircleFilled(c, 11.0f, bg);
        dl.AddCircle(c, 11.0f, edge, hot ? 1.5f : 1.0f);
        switch (ic.kind) {
            case 0: {   // camera: body + lens
                dl.AddRectFilled(ImVec2(c.x - 6.5f, c.y - 4.0f), ImVec2(c.x + 2.5f, c.y + 4.0f), fg, 1.5f);
                dl.AddTriangleFilled(ImVec2(c.x + 2.5f, c.y), ImVec2(c.x + 7.0f, c.y - 4.0f), ImVec2(c.x + 7.0f, c.y + 4.0f), fg);
                dl.AddCircleFilled(ImVec2(c.x - 4.0f, c.y - 5.5f), 2.0f, fg);
                dl.AddCircleFilled(ImVec2(c.x + 0.5f, c.y - 5.5f), 2.0f, fg);
                break;
            }
            case 1: case 3: {   // directional / spot: sun with rays
                dl.AddCircleFilled(c, 3.6f, fg);
                for (int i = 0; i < 8; ++i) {
                    float a = (float)i / 8 * 2 * kPi;
                    ImVec2 d(std::cos(a), std::sin(a));
                    dl.AddLine(ImVec2(c.x + d.x * 5.5f, c.y + d.y * 5.5f), ImVec2(c.x + d.x * 8.0f, c.y + d.y * 8.0f), fg, 1.4f);
                }
                if (ic.kind == 3) dl.AddCircle(c, 5.0f, fg, 1.0f);
                break;
            }
            case 2: {   // point: bulb
                dl.AddCircleFilled(ImVec2(c.x, c.y - 1.5f), 4.8f, fg);
                dl.AddRectFilled(ImVec2(c.x - 2.5f, c.y + 3.0f), ImVec2(c.x + 2.5f, c.y + 6.5f), fg, 1.0f);
                break;
            }
            case 4: {   // audio: speaker
                dl.AddRectFilled(ImVec2(c.x - 6.0f, c.y - 2.5f), ImVec2(c.x - 3.0f, c.y + 2.5f), fg);
                dl.AddQuadFilled(ImVec2(c.x - 3.0f, c.y - 2.5f), ImVec2(c.x + 1.5f, c.y - 6.0f), ImVec2(c.x + 1.5f, c.y + 6.0f), ImVec2(c.x - 3.0f, c.y + 2.5f), fg);
                dl.AddLine(ImVec2(c.x + 4.0f, c.y - 3.0f), ImVec2(c.x + 5.5f, c.y), fg, 1.2f);
                dl.AddLine(ImVec2(c.x + 5.5f, c.y), ImVec2(c.x + 4.0f, c.y + 3.0f), fg, 1.2f);
                break;
            }
        }
    }
    if (hover) CanvasTooltip(dl, "%s", hover->name.c_str());
    return hover;
}

// Orientation gizmo (top-right corner): axis handles align the view, the centre toggles perspective/orthographic.
bool EditorApp::DrawOrientationGizmo(UITKCanvas& dl, const ImVec2& imgMin, float width) {
    const float r = 32.0f;
    const ImVec2 c(imgMin.x + width - r - 22.0f, imgMin.y + r + 40.0f);
    Vec3 right = cam_.Right(), up = cam_.Up(), fwd = cam_.Forward();

    struct Axis { Vec3 dir; ImU32 color; const char* label; ImVec2 p; float depth; };
    const ImU32 cx = IM_COL32(226, 82, 76, 255), cy = IM_COL32(140, 208, 74, 255), cz = IM_COL32(74, 138, 232, 255);
    Axis axes[6] = {{{1, 0, 0}, cx, "X"}, {{-1, 0, 0}, cx, nullptr}, {{0, 1, 0}, cy, "Y"},
                    {{0, -1, 0}, cy, nullptr}, {{0, 0, 1}, cz, "Z"}, {{0, 0, -1}, cz, nullptr}};
    for (Axis& a : axes) {
        a.p = ImVec2(c.x + Dot(a.dir, right) * r, c.y - Dot(a.dir, up) * r);
        a.depth = Dot(a.dir, fwd);   // > 0: points away from the viewer
    }
    int order[6] = {0, 1, 2, 3, 4, 5};
    std::sort(order, order + 6, [&](int a, int b) { return axes[a].depth > axes[b].depth; });   // far to near

    ImVec2 m = dl.mouse;
    auto dist2 = [&](ImVec2 p) { return (m.x - p.x) * (m.x - p.x) + (m.y - p.y) * (m.y - p.y); };
    int hovered = -1;
    for (int k = 5; k >= 0 && hovered < 0; --k) {   // nearest handle wins
        const Axis& a = axes[order[k]];
        float off = std::sqrt((a.p.x - c.x) * (a.p.x - c.x) + (a.p.y - c.y) * (a.p.y - c.y));
        if (off > r * 0.3f && dist2(a.p) < 9.0f * 9.0f) hovered = order[k];   // axes along the view line overlap the centre
    }
    const char* projLabel = cam_.ortho ? "Iso" : "Persp";
    ImVec2 ls = dl.CalcTextSize(projLabel);
    ImVec2 lp(c.x - ls.x * 0.5f, c.y + r + 12.0f);
    bool overLabel = m.x >= lp.x - 4 && m.x <= lp.x + ls.x + 4 && m.y >= lp.y - 2 && m.y <= lp.y + ls.y + 2;
    bool overCenter = hovered < 0 && dist2(c) < 10.0f * 10.0f;
    bool over = dl.hovered && (dist2(c) < (r + 12.0f) * (r + 12.0f) || overLabel);

    dl.AddCircleFilled(c, r + 12.0f, IM_COL32(30, 31, 36, over ? 200 : 150));
    for (int k = 0; k < 6; ++k) {
        const Axis& a = axes[order[k]];
        bool hot = over && hovered == order[k];
        if (a.label) {
            dl.AddLine(c, a.p, a.color, 2.0f);
            dl.AddCircleFilled(a.p, 8.5f, a.color);
            ImVec2 ts = dl.CalcTextSize(a.label);
            dl.AddText(ImVec2(a.p.x - ts.x * 0.5f, a.p.y - ts.y * 0.5f), IM_COL32(20, 20, 24, 255), a.label);
        } else {
            ImU32 faded = (a.color & 0x00FFFFFF) | (110u << 24);
            dl.AddCircleFilled(a.p, 6.5f, faded);
        }
        if (hot) dl.AddCircle(a.p, 10.0f, IM_COL32(255, 255, 255, 230), 1.5f);
    }
    ImU32 centerCol = over && overCenter ? IM_COL32(255, 255, 255, 255) : IM_COL32(205, 205, 212, 230);
    if (cam_.ortho) dl.AddRect(ImVec2(c.x - 5, c.y - 5), ImVec2(c.x + 5, c.y + 5), centerCol, 1.0f, 0, 2.0f);
    else dl.AddRectFilled(ImVec2(c.x - 5, c.y - 5), ImVec2(c.x + 5, c.y + 5), centerCol, 1.0f);
    dl.AddRectFilled(ImVec2(lp.x - 4, lp.y - 1), ImVec2(lp.x + ls.x + 4, lp.y + ls.y + 1), IM_COL32(30, 31, 36, 170), 3.0f);
    dl.AddText(lp, over && overLabel ? IM_COL32(255, 255, 255, 255) : IM_COL32(215, 215, 222, 200), projLabel);

    if (over && dl.Clicked(0) && !dl.alt) {
        if (hovered >= 0) AlignSceneView(-axes[hovered].dir);   // look from the clicked axis towards the pivot
        else if (overCenter || overLabel) cam_.ortho = !cam_.ortho;
    }
    if (over && hovered >= 0) {
        static const char* names[6] = {"Right", "Left", "Top", "Bottom", "Front", "Back"};
        CanvasTooltip(dl, "%s view", names[hovered]);
    }
    return over;
}

void EditorApp::AlignSceneView(const Vec3& forward) {
    Vec3 f = Normalize(forward);
    viewFromYaw_ = cam_.yaw;
    viewFromPitch_ = cam_.pitch;
    viewToPitch_ = std::asin(Clamp(-f.y, -1.0f, 1.0f)) * kRad2Deg;
    viewToYaw_ = std::fabs(f.y) > 0.999f ? 0.0f : std::atan2(f.x, f.z) * kRad2Deg;
    while (viewToYaw_ - viewFromYaw_ > 180.0f) viewToYaw_ -= 360.0f;   // shortest turn
    while (viewToYaw_ - viewFromYaw_ < -180.0f) viewToYaw_ += 360.0f;
    viewAnimT_ = 0;
    viewAnim_ = true;
}

// ------------------------------ visibility & rectangle selection -------------
void EditorApp::SyncSceneVisibility() {
    const std::string& path = Engine::Get().GetScene().path;
    if (visibilityLoaded_ && path == visibilityScene_) return;
    visibilityLoaded_ = true;
    visibilityScene_ = path;
    sceneHidden_.clear();
    scenePickLocked_.clear();
    if (path.empty()) return;
    std::string text;
    if (!ReadTextFile(Engine::Get().ProjectRoot() / "Library" / "SceneVisibility.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object() || !j.contains(path) || !j[path].is_object()) return;
    const Json& s = j[path];
    if (s.contains("hidden") && s["hidden"].is_array())
        for (auto& id : s["hidden"]) if (id.is_number_unsigned()) sceneHidden_.insert(id.get<ObjectId>());
    if (s.contains("locked") && s["locked"].is_array())
        for (auto& id : s["locked"]) if (id.is_number_unsigned()) scenePickLocked_.insert(id.get<ObjectId>());
}

void EditorApp::SaveSceneVisibility() {
    if (visibilityScene_.empty() || ephemeral_) return;
    fs::path file = Engine::Get().ProjectRoot() / "Library" / "SceneVisibility.json";
    std::string text;
    Json j = ReadTextFile(file, text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    auto sorted = [](const std::unordered_set<ObjectId>& s) {
        std::vector<ObjectId> v(s.begin(), s.end());
        std::sort(v.begin(), v.end());
        return v;
    };
    if (sceneHidden_.empty() && scenePickLocked_.empty()) j.erase(visibilityScene_);
    else j[visibilityScene_] = Json::object({{"hidden", sorted(sceneHidden_)}, {"locked", sorted(scenePickLocked_)}});
    std::error_code ec;
    fs::create_directories(file.parent_path(), ec);
    WriteTextFile(file, j.dump(2));
}

void EditorApp::SetSceneFlag(std::unordered_set<ObjectId>& set, GameObject& go, bool on, bool recursive) {
    if (on) set.insert(go.id);
    else set.erase(go.id);
    if (recursive)
        for (Transform* c : go.transform->Children()) SetSceneFlag(set, *c->gameObject, on, true);
}

void EditorApp::BoxSelect(const ImVec2& a, const ImVec2& b, const ImVec2& imgMin, const ImVec2& imgSize, bool additive) {
    float x0 = (std::min(a.x, b.x) - imgMin.x) / imgSize.x * 2.0f - 1.0f, x1 = (std::max(a.x, b.x) - imgMin.x) / imgSize.x * 2.0f - 1.0f;
    float y0 = 1.0f - (std::max(a.y, b.y) - imgMin.y) / imgSize.y * 2.0f, y1 = 1.0f - (std::min(a.y, b.y) - imgMin.y) / imgSize.y * 2.0f;
    Mat4 viewProj = sceneView_ * sceneProj_;
    std::vector<ObjectId> hits;
    for (GameObject* go : Engine::Get().GetScene().Objects()) {
        if (!go->ActiveInHierarchy() || !IsPickable(go->id)) continue;
        AABB bounds;
        Vec3 p = GetObjectBounds(*go, bounds) ? (bounds.min + bounds.max) * 0.5f : go->transform->Position();
        Vec3 viewPos = sceneView_.TransformPoint(p);
        if (!cam_.ortho && viewPos.z <= 0.0f) continue;   // behind the camera
        Vec3 ndc = viewProj.Project(p);
        if (ndc.x >= x0 && ndc.x <= x1 && ndc.y >= y0 && ndc.y <= y1) hits.push_back(go->id);
    }
    if (!additive) {
        Select(hits.empty() ? 0 : hits.front());
        if (hits.size() > 1) extraSelection_.assign(hits.begin() + 1, hits.end());
        return;
    }
    for (ObjectId id : hits) {
        if (IsSelected(id)) continue;
        if (selected_ == 0) { Select(id); continue; }
        extraSelection_.push_back(id);
    }
}

// ------------------------------ game view ------------------------------------
// Game view (FR-PLY-02): aspect ratios and fixed resolutions (plus custom sizes), display scale, statistics, gizmos,
// rendering on/off, Maximize On Play and Mute Audio. Settings are kept in Library/GameView.json.
void EditorApp::LoadGameViewSettings() {
    gameSizes_ = {{"Free Aspect", 0, 0, 0},     {"16:9", 0, 0, 16.0f / 9.0f}, {"16:10", 0, 0, 16.0f / 10.0f},
                  {"4:3", 0, 0, 4.0f / 3.0f},   {"5:4", 0, 0, 5.0f / 4.0f},   {"1:1", 0, 0, 1.0f},
                  {"21:9", 0, 0, 21.0f / 9.0f}, {"Full HD (1920x1080)", 1920, 1080, 0}, {"HD (1280x720)", 1280, 720, 0},
                  {"QHD (2560x1440)", 2560, 1440, 0}, {"Portrait (1080x1920)", 1080, 1920, 0}};
    builtinGameSizes_ = (int)gameSizes_.size();
    std::string text;
    if (!ReadTextFile(projectRoot_ / "Library" / "GameView.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return;
    if (j.contains("custom") && j["custom"].is_array())
        for (auto& c : j["custom"])
            if (c.is_object()) gameSizes_.push_back({c.value("name", std::string("Custom")), c.value("w", 0), c.value("h", 0), 0});
    gameSizeIndex_ = std::clamp(j.value("size", 0), 0, (int)gameSizes_.size() - 1);
    gameScale_ = std::clamp(j.value("scale", 0.0f), 0.0f, 8.0f);
    showStats_ = j.value("stats", showStats_);
    gameGizmos_ = j.value("gizmos", false);
    gameRender_ = j.value("render", true);
    maximizeOnPlay_ = j.value("maximizeOnPlay", false);
    muteAudio_ = j.value("muteAudio", false);
}

void EditorApp::SaveGameViewSettings() {
    if (ephemeral_ || !hasProject_) return;
    Json custom = Json::array();
    for (size_t i = (size_t)builtinGameSizes_; i < gameSizes_.size(); ++i)
        custom.push_back(Json::object({{"name", gameSizes_[i].name}, {"w", gameSizes_[i].w}, {"h", gameSizes_[i].h}}));
    Json j = Json::object({{"size", gameSizeIndex_}, {"scale", gameScale_}, {"stats", showStats_}, {"gizmos", gameGizmos_},
                           {"render", gameRender_}, {"maximizeOnPlay", maximizeOnPlay_}, {"muteAudio", muteAudio_}, {"custom", custom}});
    WriteTextFile(projectRoot_ / "Library" / "GameView.json", j.dump(2));
}

void EditorApp::DrawGameView() {
    Engine& e = Engine::Get();
    bool maximized = maximizeOnPlay_ && e.State() != PlayState::Edit;
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    bool open;
    if (maximized) {
        // Covers the whole dock area while playing; the docked windows keep their places.
        ImGuiViewport* vp = ImGui::GetMainViewport();
        const float toolbarH = 40.0f;
        ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x, vp->WorkPos.y + toolbarH));
        ImGui::SetNextWindowSize(ImVec2(vp->WorkSize.x, vp->WorkSize.y - toolbarH));
        ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, uitkWindowsEnabled_ ? 0.0f : ImGui::GetStyle().WindowBorderSize);
        open = ImGui::Begin("Game (Maximized)###GameMax", nullptr,
                            ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoCollapse |
                                ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoBringToFrontOnFocus |
                                (uitkWindowsEnabled_ ? ImGuiWindowFlags_NoTitleBar : 0));
        ImGui::PopStyleVar();
        if (open && uitkWindowsEnabled_)   // the title: a toolkit tab strip like the docked windows'
            ToolkitWindow("Game Maximized Title", [](UITKForm& f) {
                f.Root()->SetInlineStyle("background-color: #202023; flex-direction: row; align-items: flex-end");
                auto* tab = f.Text("Game (Maximized)");
                tab->SetInlineStyle("height: 22px; padding: 2px 12px; background-color: #2E2E33; border-top-width: 2px; "
                                    "border-color: #4C8BF5; border-radius: 4px 4px 0 0; color: #E8E8EE");
            }, nullptr, 24);
    } else {
        open = DockBegin("Game", &showGame_);
    }
    ImGui::PopStyleVar();
    if (!open) { ImGui::End(); gameHovered_ = gameFocused_ = false; return; }
    if (gameSizes_.empty()) LoadGameViewSettings();

    // ---- toolbar (UI Toolkit; the IMGUI row when toolkit windows are off)
    if (uitkWindowsEnabled_) {
        gameSizeIndex_ = std::clamp(gameSizeIndex_, 0, (int)gameSizes_.size() - 1);
        ToolkitWindow("Game Toolbar", [this](UITKForm& f) { BuildGameToolbarUI(f); }, nullptr, gameCustomRow_ ? 56.0f : 28.0f);
    } else {
        bool changed = false;
        ImGui::SetCursorPos(ImVec2(6, ImGui::GetCursorPosY() + 4));   // below the dock tab bar
        ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(5, 2));
        ImGui::SetNextItemWidth(150);
        gameSizeIndex_ = std::clamp(gameSizeIndex_, 0, (int)gameSizes_.size() - 1);
        if (ImGui::BeginCombo("##gamesize", gameSizes_[(size_t)gameSizeIndex_].name.c_str())) {
            for (int i = 0; i < (int)gameSizes_.size(); ++i) {
                if (i == builtinGameSizes_) ImGui::Separator();
                ImGui::PushID(i);
                if (ImGui::Selectable(gameSizes_[(size_t)i].name.c_str(), i == gameSizeIndex_)) { gameSizeIndex_ = i; changed = true; }
                if (i >= builtinGameSizes_ && ImGui::BeginPopupContextItem("##custom")) {
                    if (ImGui::MenuItem("Remove")) {
                        gameSizes_.erase(gameSizes_.begin() + i);
                        if (gameSizeIndex_ >= (int)gameSizes_.size()) gameSizeIndex_ = 0;
                        changed = true;
                        ImGui::EndPopup();
                        ImGui::PopID();
                        break;
                    }
                    ImGui::EndPopup();
                }
                ImGui::PopID();
            }
            ImGui::Separator();
            ImGui::TextDisabled("Custom size");
            ImGui::SetNextItemWidth(70);
            ImGui::InputInt("##cw", &customGameW_, 0);
            ImGui::SameLine();
            ImGui::TextUnformatted("x");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(70);
            ImGui::InputInt("##ch", &customGameH_, 0);
            ImGui::SameLine();
            if (ImGui::Button("Add") && customGameW_ > 0 && customGameH_ > 0) {
                gameSizes_.push_back({std::to_string(customGameW_) + "x" + std::to_string(customGameH_), customGameW_, customGameH_, 0});
                gameSizeIndex_ = (int)gameSizes_.size() - 1;
                changed = true;
            }
            ImGui::EndCombo();
        }
        ImGui::SameLine();
        ImGui::SetNextItemWidth(110);
        float shownScale = gameScale_ > 0 ? gameScale_ : gameFitScale_;
        if (ImGui::SliderFloat("##scale", &shownScale, 0.1f, 4.0f, "Scale %.2fx", ImGuiSliderFlags_Logarithmic)) { gameScale_ = shownScale; changed = true; }
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Double-click: fit to the window");
        if (ImGui::IsItemHovered() && ImGui::IsMouseDoubleClicked(0)) { gameScale_ = 0; changed = true; }
        ImGui::SameLine();
        changed |= ImGui::Checkbox("Maximize On Play", &maximizeOnPlay_);
        ImGui::SameLine();
        if (ImGui::Checkbox("Mute Audio", &muteAudio_)) changed = true;
        ImGui::SameLine();
        changed |= ImGui::Checkbox("Stats", &showStats_);
        ImGui::SameLine();
        changed |= ImGui::Checkbox("Gizmos", &gameGizmos_);
        ImGui::SameLine();
        changed |= ImGui::Checkbox("Render", &gameRender_);
        ImGui::PopStyleVar();
        if (changed) SaveGameViewSettings();
    }
    gameSizeIndex_ = std::clamp(gameSizeIndex_, 0, (int)gameSizes_.size() - 1);
    const GameViewSize& size = gameSizes_[(size_t)gameSizeIndex_];
    e.Audio().SetMuted(muteAudio_);

    // ---- size of the render target and of its display
    ImVec2 avail = ImGui::GetContentRegionAvail();
    if (avail.x < 8 || avail.y < 8) { ImGui::End(); return; }
    float rw = avail.x, rh = avail.y;   // render target size
    if (size.w > 0 && size.h > 0) { rw = (float)size.w; rh = (float)size.h; }
    else if (size.aspect > 0) {
        if (rw / rh > size.aspect) rw = rh * size.aspect; else rh = rw / size.aspect;
    }
    gameFitScale_ = std::min(avail.x / rw, avail.y / rh);
    if (size.w == 0) gameFitScale_ = std::min(gameFitScale_, 1.0f);
    float scale = gameScale_ > 0 ? gameScale_ : gameFitScale_;
    // Aspect/free sizes render at the displayed size (sharp), fixed resolutions at their own size.
    if (size.w == 0) { rw *= scale; rh *= scale; scale = 1.0f; }
    int iw = std::max(1, (int)rw), ih = std::max(1, (int)rh);
    if (!gameRT_) gameRT_ = renderer_.CreateRenderTarget(iw, ih);
    else if (gameRT_->width != iw || gameRT_->height != ih) renderer_.ResizeRenderTarget(*gameRT_, iw, ih);
    gameSize_ = ImVec2((float)iw, (float)ih);
    float dw = iw * scale, dh = ih * scale;

    ImGui::BeginChild("##gameimage", ImVec2(0, 0), ImGuiChildFlags_None,
                      (dw > avail.x + 1 || dh > avail.y + 1) ? ImGuiWindowFlags_HorizontalScrollbar : ImGuiWindowFlags_NoScrollbar);
    ImVec2 start = ImGui::GetCursorScreenPos();
    float offX = std::max(0.0f, (avail.x - dw) * 0.5f), offY = std::max(0.0f, (avail.y - dh) * 0.5f);
    ImGui::SetCursorScreenPos(ImVec2(start.x + offX, start.y + offY));
    ImVec2 imgMin = ImGui::GetCursorScreenPos();
    // The view is a UI Toolkit canvas (the rendered image and its labels); UI editing draws over it afterwards.
    static UITKCanvas* view = new UITKCanvas("Game View");
    view->Draw(renderer_, "##gameview", ImVec2(dw, dh), [&](UITKCanvas& dl) {
        gameHovered_ = dl.hovered;
        if (gameRender_) {
            dl.AddImage(gameRT_->srv.Get(), imgMin, ImVec2(imgMin.x + dw, imgMin.y + dh));
        } else {
            dl.AddRectFilled(imgMin, ImVec2(imgMin.x + dw, imgMin.y + dh), IM_COL32(24, 25, 29, 255));
            const char* msg = "Rendering disabled";
            ImVec2 ts = dl.CalcTextSize(msg);
            dl.AddText(ImVec2(imgMin.x + (dw - ts.x) * 0.5f, imgMin.y + dh * 0.5f), IM_COL32(170, 170, 180, 255), msg);
        }
        if (e.State() != PlayState::Edit) {
            ImU32 col = e.State() == PlayState::Paused ? IM_COL32(230, 160, 40, 255) : IM_COL32(60, 130, 230, 255);
            dl.AddRect(imgMin, ImVec2(imgMin.x + dw, imgMin.y + dh), col, 0, 2.0f);
        }
        if (gameRender_ && !FindMainCamera(e.GetScene())) {
            const char* msg = "No camera rendering";
            ImVec2 ts = dl.CalcTextSize(msg);
            dl.AddText(ImVec2(imgMin.x + (dw - ts.x) * 0.5f, imgMin.y + dh * 0.5f), IM_COL32(240, 200, 120, 255), msg);
        }
    });
    gameFocused_ = ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows);

    // Input mapping for scripts (pixels of the render target).
    e.inputOrigin = {imgMin.x, imgMin.y};
    e.inputScale = scale;
    e.screenWidth = iw;
    e.screenHeight = ih;

    UpdateUIEditing(imgMin, iw, ih, scale);

    ImGui::EndChild();

    if (showStats_) {
        // Statistics panel (top-right of the view).
        const RendererStats& s = renderer_.Stats();
        ImVec2 wp = ImGui::GetWindowPos(), ws = ImGui::GetWindowSize();
        ImGui::SetNextWindowPos(ImVec2(wp.x + ws.x - 10, wp.y + (uitkWindowsEnabled_ ? 66.0f : 34.0f)), ImGuiCond_Always, ImVec2(1, 0));
        ImGui::SetNextWindowBgAlpha(0.78f);
        if (uitkWindowsEnabled_) {
            gameStatsScreen_ = {iw, ih};
            gameStatsScale_ = scale;
            ImGui::SetNextWindowSize(ImVec2(220, 162));
            ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
        }
        bool statsOpen = ImGui::Begin("##gamestats", nullptr, (uitkWindowsEnabled_ ? 0 : ImGuiWindowFlags_AlwaysAutoResize) | ImGuiWindowFlags_NoDecoration |
                                                                  ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav |
                                                                  ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoInputs);
        if (uitkWindowsEnabled_) ImGui::PopStyleVar();
        if (statsOpen && ToolkitWindow("Game Statistics", [this](UITKForm& f) { BuildGameStatsUI(f); })) {
        } else if (statsOpen) {
            ImGui::TextUnformatted("Statistics");
            ImGui::Separator();
            ImGui::Text("FPS          %.0f (%.1f ms)", fpsSmooth_, 1000.0f / std::max(fpsSmooth_, 1.0f));
            ImGui::Text("Draw calls   %d", (int)s.drawCalls);
            ImGui::Text("Triangles    %d", (int)s.triangles);
            ImGui::Text("Lights       %d", (int)s.lights);
            ImGui::Text("Screen       %dx%d (x%.2f)", iw, ih, scale);
            ImGui::Text("Objects      %d", (int)e.GetScene().Objects().size());
            ImGui::Text("Audio        %s", muteAudio_ ? "muted" : "on");
        }
        ImGui::End();
    }
    ImGui::End();
}

// ------------------------------- rendering -----------------------------------
void EditorApp::BuildSceneOverlays() {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    Vec3 camPos = cam_.position;
    for (const auto& l : e.DebugLines()) renderer_.DrawLine(l.a, l.b, l.color, true);
    DrawNavMeshOverlay();

    // Ground grid (fades with distance).
    if (showGrid_) {
        float step = 1.0f;
        float dist = std::fabs(camPos.y) + 5.0f;
        if (dist > 40) step = 10.0f;
        else if (dist > 14) step = 5.0f;
        int n = 40;
        float cx = std::round(camPos.x / step) * step, cz = std::round(camPos.z / step) * step;
        float extent = n * step;
        for (int i = -n; i <= n; ++i) {
            float x = cx + i * step, z = cz + i * step;
            float fadeX = 1.0f - std::fabs(i) / (float)n;
            Color cX{0.5f, 0.5f, 0.52f, 0.28f * fadeX};
            Color cZ = cX;
            bool major = (std::lround(x / step) % 10) == 0;
            if (major) cX.a = 0.45f * fadeX;
            if ((std::lround(z / step) % 10) == 0) cZ.a = 0.45f * fadeX;
            if (std::fabs(x) < 1e-3f) cX = {0.3f, 0.5f, 0.95f, 0.8f * fadeX};     // Z axis (blue)
            if (std::fabs(z) < 1e-3f) cZ = {0.92f, 0.3f, 0.28f, 0.8f * fadeX};    // X axis (red)
            renderer_.DrawLine({x, 0, cz - extent}, {x, 0, cz + extent}, cX, true);
            renderer_.DrawLine({cx - extent, 0, z}, {cx + extent, 0, z}, cZ, true);
        }
    }

    if (showGizmos_) {
        for (const auto& l : e.GizmoLines()) renderer_.DrawLine(l.a, l.b, l.color, true);   // OnDrawGizmos...
        // Cameras and lights.
        for (GameObject* go : scene.Objects()) {
            if (!go->ActiveInHierarchy() || IsSceneHidden(go->id)) continue;
            bool selected = IsSelected(go->id);
            Vec3 p = go->transform->Position();
            float s = GizmoSize(p) * 0.12f;
            if (auto* cam = go->GetComponent<Camera>(); cam && gizmoCats_.cameras) {
                Color c = selected ? Color{1.0f, 0.85f, 0.3f, 1} : Color{0.65f, 0.75f, 0.9f, 0.9f};
                Quat r = go->transform->Rotation();
                float len = selected ? 2.0f : 1.2f;
                float hh = std::tan(cam->fieldOfView * 0.5f * kDeg2Rad) * len, hw = hh * (16.0f / 9.0f);
                Vec3 f = p + r.Rotate({0, 0, len});
                Vec3 rt = r.Rotate({1, 0, 0}), up = r.Rotate({0, 1, 0});
                Vec3 c0 = f + rt * hw + up * hh, c1 = f - rt * hw + up * hh, c2 = f - rt * hw - up * hh, c3 = f + rt * hw - up * hh;
                for (const Vec3& q : {c0, c1, c2, c3}) renderer_.DrawLine(p, q, c, true);
                renderer_.DrawLine(c0, c1, c, true); renderer_.DrawLine(c1, c2, c, true);
                renderer_.DrawLine(c2, c3, c, true); renderer_.DrawLine(c3, c0, c, true);
            }
            if (auto* l = go->GetComponent<Light>(); l && gizmoCats_.lights) {
                Color c = selected ? Color{1.0f, 0.9f, 0.3f, 1} : Color{0.95f, 0.85f, 0.45f, 0.9f};
                Quat r = go->transform->Rotation();
                // (the sun / bulb icon is drawn on the Scene view canvas, DrawSceneIcons)
                if (l->type != (int)LightType::Point) {
                    Vec3 dir = r.Rotate({0, 0, 1});
                    renderer_.DrawLine(p, p + dir * (s * 8.0f), c, false);
                    renderer_.DrawArrowHead(p + dir * (s * 8.0f), dir, s * 2.0f, s * 0.7f, c, false);
                }
                if (selected && l->type != (int)LightType::Directional) {
                    Color rc{c.r, c.g, c.b, 0.55f};
                    renderer_.DrawCircle(p, {1, 0, 0}, {0, 1, 0}, l->range, rc, true, 48);
                    renderer_.DrawCircle(p, {1, 0, 0}, {0, 0, 1}, l->range, rc, true, 48);
                    renderer_.DrawCircle(p, {0, 1, 0}, {0, 0, 1}, l->range, rc, true, 48);
                }
            }
        }

        // Colliders of the selected object.
        if (GameObject* sel = SelectedObject()) {
            const Mat4& world = sel->transform->LocalToWorld();
            Vec3 pos = sel->transform->Position();
            Vec3 ls = sel->transform->LossyScale();
            for (auto& c : sel->Components()) {
                Color gc{0.35f, 0.95f, 0.45f, 1};
                if (gizmoCats_.audio) {
                    auto sphere = [&](float r, const Color& col) {
                        renderer_.DrawCircle(pos, {1, 0, 0}, {0, 1, 0}, r, col, true, 48);
                        renderer_.DrawCircle(pos, {1, 0, 0}, {0, 0, 1}, r, col, true, 48);
                        renderer_.DrawCircle(pos, {0, 1, 0}, {0, 0, 1}, r, col, true, 48);
                    };
                    if (auto* as = dynamic_cast<AudioSource*>(c.get()); as && as->spatialBlend > 0) {
                        sphere(as->minDistance, {0.45f, 0.7f, 1.0f, 0.8f});
                        sphere(as->maxDistance, {0.45f, 0.7f, 1.0f, 0.4f});
                    } else if (auto* rz = dynamic_cast<AudioReverbZone*>(c.get())) {
                        sphere(rz->minDistance, {0.8f, 0.55f, 1.0f, 0.8f});
                        sphere(rz->maxDistance, {0.8f, 0.55f, 1.0f, 0.4f});
                    }
                }
                if (auto* vol = dynamic_cast<Volume*>(c.get()); vol && !vol->isGlobal) {   // local post-processing volume
                    renderer_.DrawBox(world, {0, 0, 0}, vol->size * 0.5f, {0.4f, 0.85f, 1.0f, 0.9f}, true);
                    if (vol->blendDistance > 0) {
                        Vec3 sc = sel->transform->LossyScale();
                        Vec3 pad{vol->blendDistance / std::max(std::fabs(sc.x), 1e-4f), vol->blendDistance / std::max(std::fabs(sc.y), 1e-4f),
                                 vol->blendDistance / std::max(std::fabs(sc.z), 1e-4f)};
                        renderer_.DrawBox(world, {0, 0, 0}, vol->size * 0.5f + pad, {0.4f, 0.85f, 1.0f, 0.35f}, true);
                    }
                }
                if (!gizmoCats_.colliders || physDebug_.colliders) continue;   // the physics debugger draws them all
                if (DrawCollider2D(renderer_, world, ls, c.get(), gc)) continue;
                if (auto* b = dynamic_cast<BoxCollider*>(c.get())) {
                    renderer_.DrawBox(world, b->center, b->size * 0.5f, gc, true);
                } else if (auto* s = dynamic_cast<SphereCollider*>(c.get())) {
                    Vec3 center = world.TransformPoint(s->center);
                    float r = s->radius * std::max({std::fabs(ls.x), std::fabs(ls.y), std::fabs(ls.z)});
                    renderer_.DrawCircle(center, {1, 0, 0}, {0, 1, 0}, r, gc, true, 32);
                    renderer_.DrawCircle(center, {1, 0, 0}, {0, 0, 1}, r, gc, true, 32);
                    renderer_.DrawCircle(center, {0, 1, 0}, {0, 0, 1}, r, gc, true, 32);
                } else if (auto* cp = dynamic_cast<CapsuleCollider*>(c.get())) {
                    Vec3 center = world.TransformPoint(cp->center);
                    float r = cp->radius * std::max(std::fabs(ls.x), std::fabs(ls.z));
                    float halfCyl = std::max(cp->height * std::fabs(ls.y) * 0.5f - r, 0.0f);
                    Vec3 top = center + Vec3{0, halfCyl, 0}, bot = center - Vec3{0, halfCyl, 0};
                    renderer_.DrawCircle(top, {1, 0, 0}, {0, 0, 1}, r, gc, true, 24);
                    renderer_.DrawCircle(bot, {1, 0, 0}, {0, 0, 1}, r, gc, true, 24);
                    renderer_.DrawCircle(top + Vec3{0, 0, 0}, {1, 0, 0}, {0, 1, 0}, r, gc, true, 24);
                    renderer_.DrawCircle(bot, {1, 0, 0}, {0, 1, 0}, r, gc, true, 24);
                    renderer_.DrawCircle(top, {0, 0, 1}, {0, 1, 0}, r, gc, true, 24);
                    renderer_.DrawCircle(bot, {0, 0, 1}, {0, 1, 0}, r, gc, true, 24);
                    for (int i = 0; i < 4; ++i) {
                        float a = (float)i / 4 * 2 * kPi;
                        Vec3 off{std::cos(a) * r, 0, std::sin(a) * r};
                        renderer_.DrawLine(top + off, bot + off, gc, true);
                    }
                }
            }
            (void)pos;
        }

        if (physDebug_.colliders || physDebug_.contacts) DrawPhysicsDebug();

        // Selection bounds + transform gizmo.
        if (GameObject* sel = SelectedObject()) {
            AABB b;
            if (GetHierarchyBounds(*sel, b)) renderer_.DrawBox(b, {1.0f, 0.62f, 0.15f, 1}, false);
            for (ObjectId id : extraSelection_) {
                GameObject* other = scene.Find(id);
                AABB ob;
                if (other && GetHierarchyBounds(*other, ob)) renderer_.DrawBox(ob, {1.0f, 0.78f, 0.45f, 1}, false);
            }
        }
    }
}

void EditorApp::RenderViews() {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();

    // Game view first (script debug lines; script gizmos when its Gizmos toggle is on). Lines the Scene view's tools
    // queued during the UI pass (brush rings, tile cursors) are kept aside for the Scene view.
    if ((showGame_ || GameMaximized()) && gameRT_ && gameRender_) {
        renderer_.StashLines();
        ViewParams vp;
        vp.drawDebugLines = true;
        for (const auto& l : e.DebugLines()) renderer_.DrawLine(l.a, l.b, l.color, true);
        if (gameGizmos_) for (const auto& l : e.GizmoLines()) renderer_.DrawLine(l.a, l.b, l.color, true);
        float aspect = (float)gameRT_->width / (float)std::max(gameRT_->height, 1);
        if (Camera* cam = FindMainCamera(scene)) {
            vp.view = cam->View();
            vp.proj = cam->Projection(aspect);
            vp.cameraPos = cam->gameObject->transform->Position();
            vp.clearColor = cam->background;
            vp.useSkybox = cam->useSkybox;
            vp.cullingMask = cam->cullingMask;
            vp.post = ResolvePostSettings(scene, cam->gameObject, vp.cameraPos);   // PostProcess + volumes
        } else {
            vp.view = Mat4::LookAtLH({0, 2, -6}, {0, 0, 0}, {0, 1, 0});
            vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, aspect, 0.1f, 500.0f);
            vp.cameraPos = {0, 2, -6};
            vp.clearColor = {0.1f, 0.1f, 0.1f, 1};
            vp.useSkybox = false;
        }
        renderer_.SetFrameCapture(frameDebugEnabled_, frameDebugSelected_);   // Frame Debugger records the Game view
        renderer_.RenderScene(scene, vp, *gameRT_);
        UIDrawData ui;
        e.UI().Build(scene, gameRT_->width, gameRT_->height, ui);
        renderer_.DrawUI(ui, *gameRT_);
        renderer_.SetFrameCapture(false);
        renderer_.RestoreLines();
    }

    if (showScene_ && sceneRT_ && !GameMaximized() && !safeMode_) {
        BuildSceneOverlays();
        ViewParams vp;
        float aspect = (float)sceneRT_->width / (float)std::max(sceneRT_->height, 1);
        vp.view = cam_.View();
        vp.proj = cam_.Projection(aspect);
        vp.cameraPos = cam_.position;
        vp.clearColor = {0.18f, 0.2f, 0.24f, 1};
        vp.drawMode = (DrawMode)drawMode_;
        vp.useSkybox = drawMode_ != (int)DrawMode::Overdraw;
        if (drawMode_ == (int)DrawMode::Overdraw) vp.clearColor = {0, 0, 0, 1};
        vp.hidden = sceneHidden_.empty() ? nullptr : &sceneHidden_;
        renderer_.RenderScene(scene, vp, *sceneRT_);
    }
}

}  // namespace prism::editor
