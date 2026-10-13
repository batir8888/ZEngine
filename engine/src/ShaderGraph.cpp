#include "prism/ShaderGraph.h"

#include <algorithm>
#include <functional>
#include <map>
#include <set>
#include <sstream>

#include "prism/Assets.h"

namespace prism {

namespace {

// ---------------------------------------------------------------- node library
struct Ctx;
using EmitFn = std::function<std::vector<std::string>(Ctx&, const SGNode&, const std::vector<std::string>& in, int dyn)>;

struct NodeDef {
    std::string type, category, description;
    std::vector<SGPort> in, out;
    EmitFn emit;
};

SGPort P(const char* name, int dims, float a = 0, float b = 0, float c = 0, float d = 0, const char* special = "") {
    SGPort p;
    p.name = name;
    p.dims = dims;
    p.def[0] = a; p.def[1] = b; p.def[2] = c; p.def[3] = d;
    p.special = special;
    return p;
}

std::string F(float v) {
    char b[32];
    std::snprintf(b, sizeof(b), "%.6g", v);
    std::string s = b;
    if (s.find_first_of(".eEn") == std::string::npos) s += ".0";
    return s;
}

std::string Vec(int dims, const float* v) {
    if (dims <= 1) return F(v[0]);
    std::string s = "float" + std::to_string(dims) + "(";
    for (int i = 0; i < dims; ++i) s += (i ? ", " : "") + F(v[i]);
    return s + ")";
}

std::string Cast(const std::string& e, int from, int to) {
    if (from == to || to <= 0) return e;
    if (from == 1) return "((float" + std::to_string(to) + ")(" + e + "))";
    if (from > to) return "(" + e + ")." + std::string("xyzw").substr(0, to);
    std::string s = "float" + std::to_string(to) + "(" + e;
    for (int i = from; i < to; ++i) s += i == 3 ? ", 1.0" : ", 0.0";
    return s + ")";
}

using Out = std::vector<std::string>;

EmitFn Unary(const char* fmt) {
    return [fmt](Ctx&, const SGNode&, const std::vector<std::string>& in, int) {
        std::string s = fmt;
        s.replace(s.find("{0}"), 3, in[0]);
        return Out{s};
    };
}
EmitFn Expr(std::string fmt) {
    return [fmt](Ctx&, const SGNode&, const std::vector<std::string>& in, int) {
        std::string s = fmt;
        for (size_t i = 0; i < in.size(); ++i) {
            std::string tag = "{" + std::to_string(i) + "}";
            for (size_t at; (at = s.find(tag)) != std::string::npos;) s.replace(at, tag.size(), in[i]);
        }
        return Out{s};
    };
}

const std::vector<NodeDef>& Library();

}  // namespace

// ---------------------------------------------------------------- generation context
namespace {

struct Ctx {
    const ShaderGraph* g = nullptr;
    bool vertex = false;
    std::string prefix;               // variable prefix (nested sub graphs)
    std::string suffix;               // function suffix per stage ("_V" / "_F")
    bool inSubgraph = false;
    std::string body;
    std::map<int, std::vector<std::string>> vars;
    std::map<int, std::vector<int>> dims;
    std::set<int> visiting;
    std::vector<std::string>* errors = nullptr;
    std::string* functions = nullptr;         // file-scope functions of this stage
    std::set<std::string>* definedFunctions = nullptr;
    std::set<std::string>* keywords = nullptr;
    std::set<std::string>* includes = nullptr;
    std::set<std::string>* helpers = nullptr;
    int depth = 0;
    void Error(const std::string& e) { if (errors && std::find(errors->begin(), errors->end(), e) == errors->end()) errors->push_back(e); }
};

const NodeDef* DefOf(const std::string& type) {
    for (auto& d : Library()) if (d.type == type) return &d;
    return nullptr;
}

const char* kNoiseHelpers = R"(
float PrismSGHash(float2 p) { return frac(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }
float PrismSGValueNoise(float2 uv) {
    float2 i = floor(uv), f = frac(uv);
    float2 u = f * f * (3.0 - 2.0 * f);
    float a = PrismSGHash(i), b = PrismSGHash(i + float2(1, 0)), c = PrismSGHash(i + float2(0, 1)), d = PrismSGHash(i + float2(1, 1));
    return lerp(lerp(a, b, u.x), lerp(c, d, u.x), u.y);
}
float PrismSGSimpleNoise(float2 uv, float scale) {
    float t = 0.0;
    float amp = 0.5;
    [unroll] for (int i = 0; i < 3; ++i) { float freq = pow(2.0, i); t += PrismSGValueNoise(uv * scale / freq) * amp; amp *= 0.5; }
    return t / 0.875;
}
float2 PrismSGGradientDir(float2 p) {
    float h = PrismSGHash(p) * 6.2831853;
    return float2(cos(h), sin(h));
}
float PrismSGGradientNoise(float2 uv, float scale) {
    float2 p = uv * scale;
    float2 i = floor(p), f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    float a = dot(PrismSGGradientDir(i), f), b = dot(PrismSGGradientDir(i + float2(1, 0)), f - float2(1, 0));
    float c = dot(PrismSGGradientDir(i + float2(0, 1)), f - float2(0, 1)), d = dot(PrismSGGradientDir(i + float2(1, 1)), f - float2(1, 1));
    return lerp(lerp(a, b, u.x), lerp(c, d, u.x), u.y) + 0.5;
}
)";

std::vector<std::string> EmitNode(Ctx& c, int id);

// Value of one input of a node (connected output, edited default, stage input or the port default).
std::string InputExpr(Ctx& c, const SGNode& n, int port, const SGPort& p, int want) {
    if (const SGEdge* e = c.g->InputEdge(n.id, port)) {
        auto vars = EmitNode(c, e->fromNode);
        if (e->fromPort >= (int)vars.size()) return "0";
        int from = c.dims[e->fromNode][e->fromPort];
        if (want == 0 || from == 0) {
            if (want != from) c.Error("A texture can only connect to a texture input (" + n.type + "." + p.name + ")");
            return vars[e->fromPort];
        }
        return Cast(vars[e->fromPort], from, want);
    }
    if (want == 0) {
        c.Error(n.type + " (node " + std::to_string(n.id) + "): connect a texture property to '" + p.name + "'");
        return "_PrismMissingTexture";
    }
    std::string key = "in." + p.name;
    if (n.params.contains(key) && n.params[key].is_array()) {
        float v[4] = {0, 0, 0, 0};
        for (size_t i = 0; i < 4 && i < n.params[key].size(); ++i) v[i] = n.params[key][i].get<float>();
        int d = std::max(1, p.dims < 0 ? (int)std::clamp<size_t>(n.params[key].size(), 1, 4) : p.dims);
        return Cast(Vec(d, v), d, want);
    }
    if (!p.special.empty()) {
        if (p.special == "uv") return Cast("inp.uv", 2, want);
        if (p.special == "wpos") return Cast("inp.wpos", 3, want);
        if (p.special == "normal") return Cast("inp.nrm", 3, want);
        if (p.special == "viewdir") return Cast("normalize(_WorldSpaceCameraPos - inp.wpos)", 3, want);
    }
    int d = p.dims < 0 ? 1 : p.dims;
    return Cast(Vec(d, p.def), d, want);
}

// Resolved width of the dynamic ports of a node: the widest connected value (1 when nothing is connected).
int DynamicDims(Ctx& c, const SGNode& n, const std::vector<SGPort>& ins) {
    int dyn = 1;
    for (size_t i = 0; i < ins.size(); ++i) {
        if (ins[i].dims != -1) continue;
        if (const SGEdge* e = c.g->InputEdge(n.id, (int)i)) {
            EmitNode(c, e->fromNode);
            int d = c.dims[e->fromNode].size() > (size_t)e->fromPort ? c.dims[e->fromNode][e->fromPort] : 1;
            dyn = std::max(dyn, d);
        } else if (n.params.contains("in." + ins[i].name) && n.params["in." + ins[i].name].is_array()) {
            dyn = std::max(dyn, (int)std::clamp<size_t>(n.params["in." + ins[i].name].size(), 1, 4));
        }
    }
    return dyn;
}

std::string TypeName(int d) { return d <= 1 ? "float" : "float" + std::to_string(d); }

std::string GenerateSubgraphFunction(Ctx& c, const std::string& assetRef, const ShaderGraph& sub, std::vector<int>& outDims);

std::vector<std::string> EmitNode(Ctx& c, int id) {
    auto it = c.vars.find(id);
    if (it != c.vars.end()) return it->second;
    const SGNode* n = c.g->Find(id);
    if (!n) return {};
    if (c.visiting.count(id)) { c.Error("The graph has a cycle at node " + std::to_string(id)); return {}; }
    c.visiting.insert(id);
    auto ins = c.g->Inputs(*n);
    auto outs = c.g->Outputs(*n);
    int dyn = DynamicDims(c, *n, ins);
    std::vector<std::string> inExprs;
    for (size_t i = 0; i < ins.size(); ++i) inExprs.push_back(InputExpr(c, *n, (int)i, ins[i], ins[i].dims == -1 ? dyn : ins[i].dims));
    std::vector<std::string> exprs;
    std::vector<int> outDims;
    for (auto& o : outs) outDims.push_back(o.dims == -1 ? dyn : o.dims);
    std::string var = c.prefix + "n" + std::to_string(id);

    if (n->type == "Property") {
        std::string name = n->params.value("property", std::string());
        auto p = std::find_if(c.g->properties.begin(), c.g->properties.end(), [&](const SGProperty& x) { return x.name == name; });
        if (p == c.g->properties.end()) c.Error("Property node uses an unknown property '" + name + "'");
        exprs.push_back(c.inSubgraph ? "p" + name : name);
    } else if (n->type == "SubGraph") {
        std::string ref = n->params.value("asset", std::string());
        auto& db = AssetDatabase::Get();
        std::string text;
        ShaderGraph sub;
        std::string path = db.PathFromRef(ref);
        if (path.empty() || !ReadTextFile(db.AbsolutePath(path), text) || !ShaderGraph::FromJson(Json::parse(text, nullptr, false), sub) || !sub.subgraph) {
            c.Error("Sub Graph node " + std::to_string(id) + ": the sub graph asset is missing or invalid");
        } else if (c.depth > 8) {
            c.Error("Sub graphs are nested too deeply (or contain themselves)");
        } else {
            std::vector<int> subDims;
            std::string fn = GenerateSubgraphFunction(c, ref, sub, subDims);
            std::string call = fn + "(inp";
            for (auto& e : inExprs) call += ", " + e;
            for (size_t k = 0; k < subDims.size(); ++k) {
                c.body += "    " + TypeName(subDims[k]) + " " + var + "_" + std::to_string(k) + ";\n";
                call += ", " + var + "_" + std::to_string(k);
            }
            c.body += "    " + call + ");\n";
            std::vector<std::string> names;
            for (size_t k = 0; k < subDims.size(); ++k) names.push_back(var + "_" + std::to_string(k));
            c.vars[id] = names;
            c.dims[id] = subDims;
            c.visiting.erase(id);
            return names;
        }
        for (size_t k = 0; k < outs.size(); ++k) exprs.push_back("0");
    } else if (n->type == "Custom Function") {
        std::string fname = n->params.value("function", std::string("MyFunction"));
        bool file = n->params.value("mode", std::string("String")) == "File";
        std::string fn = file ? fname : c.prefix + "CF" + std::to_string(id) + "_" + fname + c.suffix;
        if (file) {
            std::string inc = n->params.value("file", std::string());
            if (inc.empty()) c.Error("Custom Function " + fname + ": choose an HLSL file");
            else c.includes->insert(inc);
        } else if (!c.definedFunctions->count(fn)) {
            c.definedFunctions->insert(fn);
            std::string sig = "void " + fn + "(";
            bool first = true;
            for (auto& p : ins) { sig += (first ? "" : ", ") + TypeName(p.dims) + " " + p.name; first = false; }
            for (auto& p : outs) { sig += (first ? "" : ", ") + std::string("out ") + TypeName(p.dims) + " " + p.name; first = false; }
            *c.functions += sig + ") {\n" + n->params.value("body", std::string()) + "\n}\n";
        }
        std::string call = fn + "(";
        bool first = true;
        for (auto& e : inExprs) { call += (first ? "" : ", ") + e; first = false; }
        for (size_t k = 0; k < outs.size(); ++k) {
            c.body += "    " + TypeName(outDims[k]) + " " + var + "_" + std::to_string(k) + " = 0;\n";
            call += (first ? "" : ", ") + var + "_" + std::to_string(k);
            first = false;
        }
        c.body += "    " + call + ");\n";
        std::vector<std::string> names;
        for (size_t k = 0; k < outs.size(); ++k) names.push_back(var + "_" + std::to_string(k));
        c.vars[id] = names;
        c.dims[id] = outDims;
        c.visiting.erase(id);
        return names;
    } else if (n->type == "Keyword") {
        std::string kw = n->params.value("keyword", std::string());
        if (kw.empty()) c.Error("Keyword node " + std::to_string(id) + ": choose a keyword");
        else c.keywords->insert(kw);
        std::string t = TypeName(dyn);
        c.body += "    " + t + " " + var + "_0;\n#ifdef " + kw + "\n    " + var + "_0 = " + inExprs[0] + ";\n#else\n    " + var + "_0 = " + inExprs[1] +
                  ";\n#endif\n";
        c.vars[id] = {var + "_0"};
        c.dims[id] = {dyn};
        c.visiting.erase(id);
        return c.vars[id];
    } else if (const NodeDef* def = DefOf(n->type); def && def->emit) {
        if (n->type == "Simple Noise" || n->type == "Gradient Noise") c.helpers->insert("noise");
        exprs = def->emit(c, *n, inExprs, dyn);
    } else if (n->type != "Master" && n->type != "SubgraphOutput") {
        c.Error("Unknown node type '" + n->type + "'");
        for (size_t k = 0; k < outs.size(); ++k) exprs.push_back("0");
    }
    std::vector<std::string> names;
    for (size_t k = 0; k < exprs.size() && k < outs.size(); ++k) {
        if (outDims[k] == 0) { names.push_back(exprs[k]); continue; }   // textures are referenced by name
        std::string name = var + "_" + std::to_string(k);
        c.body += "    " + TypeName(outDims[k]) + " " + name + " = " + exprs[k] + ";\n";
        names.push_back(name);
    }
    c.vars[id] = names;
    c.dims[id] = outDims;
    c.visiting.erase(id);
    return names;
}

int PropDims(const SGProperty& p) {
    switch (p.type) {
        case ShaderProperty::Color:
        case ShaderProperty::Vector: return 4;
        case ShaderProperty::Texture: return 0;
        default: return 1;
    }
}

std::string GenerateSubgraphFunction(Ctx& c, const std::string& ref, const ShaderGraph& sub, std::vector<int>& outDims) {
    std::string fn = "SG_" + ref.substr(0, 12) + c.suffix;
    const SGNode* outNode = nullptr;
    for (auto& n : sub.nodes) if (n.type == "SubgraphOutput") outNode = &n;
    outDims.clear();
    if (outNode) for (auto& p : sub.Inputs(*outNode)) outDims.push_back(std::max(1, p.dims));
    if (c.definedFunctions->count(fn)) return fn;
    c.definedFunctions->insert(fn);
    Ctx s;
    s.g = &sub;
    s.vertex = c.vertex;
    s.prefix = "s" + ref.substr(0, 6) + "_";
    s.suffix = c.suffix;
    s.inSubgraph = true;
    s.errors = c.errors;
    s.functions = c.functions;
    s.definedFunctions = c.definedFunctions;
    s.keywords = c.keywords;
    s.includes = c.includes;
    s.helpers = c.helpers;
    s.depth = c.depth + 1;
    for (auto& k : sub.keywords) c.keywords->insert(k.name);
    std::string sig = "void " + fn + "(PrismSGInputs inp";
    for (auto& p : sub.properties) {
        if (PropDims(p) == 0) { c.Error("Sub graph inputs cannot be textures (" + p.name + ")"); continue; }
        sig += ", " + TypeName(PropDims(p)) + " p" + p.name;
    }
    for (size_t k = 0; k < outDims.size(); ++k) sig += ", out " + TypeName(outDims[k]) + " o" + std::to_string(k);
    sig += ") {\n";
    std::string assigns;
    if (outNode) {
        auto ins = sub.Inputs(*outNode);
        for (size_t k = 0; k < ins.size(); ++k) assigns += "    o" + std::to_string(k) + " = " + InputExpr(s, *outNode, (int)k, ins[k], outDims[k]) + ";\n";
    } else {
        c.Error("The sub graph has no output node");
    }
    // The nested functions this needs were appended to *functions while generating; the function itself goes last.
    *c.functions += sig + s.body + assigns + "}\n";
    return fn;
}

std::string PropertyLine(const SGProperty& p) {
    std::string disp = p.display.empty() ? p.name : p.display;
    switch (p.type) {
        case ShaderProperty::Range: return "    " + p.name + " (\"" + disp + "\", Range(" + F(p.min) + ", " + F(p.max) + ")) = " + F(p.value[0]);
        case ShaderProperty::Int: return "    " + p.name + " (\"" + disp + "\", Int) = " + F(p.value[0]);
        case ShaderProperty::Color:
        case ShaderProperty::Vector:
            return "    " + p.name + " (\"" + disp + "\", " + (p.type == ShaderProperty::Color ? "Color" : "Vector") + ") = (" + F(p.value[0]) + ", " +
                   F(p.value[1]) + ", " + F(p.value[2]) + ", " + F(p.value[3]) + ")";
        case ShaderProperty::Texture: return "    " + p.name + " (\"" + disp + "\", 2D) = \"" + p.texture + "\" {}";
        default: return "    " + p.name + " (\"" + disp + "\", Float) = " + F(p.value[0]);
    }
}

}  // namespace

// ================================================================ graph model
SGNode* ShaderGraph::Find(int id) {
    for (auto& n : nodes) if (n.id == id) return &n;
    return nullptr;
}
const SGNode* ShaderGraph::Find(int id) const {
    for (auto& n : nodes) if (n.id == id) return &n;
    return nullptr;
}

int ShaderGraph::AddNode(const std::string& type, float x, float y) {
    SGNode n;
    n.id = nextId++;
    n.type = type;
    n.x = x;
    n.y = y;
    nodes.push_back(n);
    return n.id;
}

void ShaderGraph::RemoveNode(int id) {
    nodes.erase(std::remove_if(nodes.begin(), nodes.end(), [&](const SGNode& n) { return n.id == id; }), nodes.end());
    edges.erase(std::remove_if(edges.begin(), edges.end(), [&](const SGEdge& e) { return e.fromNode == id || e.toNode == id; }), edges.end());
}

const SGEdge* ShaderGraph::InputEdge(int node, int port) const {
    for (auto& e : edges) if (e.toNode == node && e.toPort == port) return &e;
    return nullptr;
}

std::vector<SGPort> ShaderGraph::Inputs(const SGNode& n) const {
    if (n.type == "Master") {
        std::vector<SGPort> p;
        if (target == "Unlit") p.push_back(P("Color", 3, 0.5f, 0.5f, 0.5f));
        else {
            p.push_back(P("Base Color", 3, 0.5f, 0.5f, 0.5f));
            p.push_back(P("Normal (World)", 3, 0, 0, 0, 0, "normal"));
            p.push_back(P("Emission", 3));
            p.push_back(P("Specular", 1, 0.3f));
            p.push_back(P("Shininess", 1, 32));
        }
        p.push_back(P("Alpha", 1, 1));
        p.push_back(P("Alpha Clip Threshold", 1, 0.5f));
        p.push_back(P("Vertex Offset", 3));
        return p;
    }
    if (n.type == "SubgraphOutput" || n.type == "Custom Function") {
        std::vector<SGPort> p;
        const Json& list = n.params.contains(n.type == "SubgraphOutput" ? "outputs" : "inputs") ? n.params[n.type == "SubgraphOutput" ? "outputs" : "inputs"] : Json::array();
        for (auto& o : list) p.push_back(P(o.value("name", std::string("In")).c_str(), std::clamp(o.value("dims", 1), 1, 4)));
        return p;
    }
    if (n.type == "SubGraph") {
        std::vector<SGPort> p;
        auto& db = AssetDatabase::Get();
        std::string text, path = db.PathFromRef(n.params.value("asset", std::string()));
        ShaderGraph sub;
        if (!path.empty() && ReadTextFile(db.AbsolutePath(path), text) && FromJson(Json::parse(text, nullptr, false), sub))
            for (auto& prop : sub.properties) {
                SGPort port = P(prop.name.c_str(), std::max(1, PropDims(prop)));
                std::memcpy(port.def, prop.value, sizeof(port.def));
                p.push_back(port);
            }
        return p;
    }
    if (const NodeDef* d = DefOf(n.type)) return d->in;
    return {};
}

std::vector<SGPort> ShaderGraph::Outputs(const SGNode& n) const {
    if (n.type == "Property") {
        std::string name = n.params.value("property", std::string());
        for (auto& p : properties)
            if (p.name == name) return {P("Out", PropDims(p))};
        return {P("Out", 1)};
    }
    if (n.type == "Custom Function") {
        std::vector<SGPort> p;
        const Json& list = n.params.contains("outputs") ? n.params["outputs"] : Json::array();
        for (auto& o : list) p.push_back(P(o.value("name", std::string("Out")).c_str(), std::clamp(o.value("dims", 1), 1, 4)));
        return p;
    }
    if (n.type == "SubGraph") {
        std::vector<SGPort> p;
        auto& db = AssetDatabase::Get();
        std::string text, path = db.PathFromRef(n.params.value("asset", std::string()));
        ShaderGraph sub;
        if (!path.empty() && ReadTextFile(db.AbsolutePath(path), text) && FromJson(Json::parse(text, nullptr, false), sub))
            for (auto& sn : sub.nodes)
                if (sn.type == "SubgraphOutput") for (auto& o : sub.Inputs(sn)) p.push_back(o);
        return p;
    }
    if (n.type == "Swizzle") {
        std::string mask = n.params.value("mask", std::string("xyz"));
        return {P("Out", std::clamp((int)mask.size(), 1, 4))};
    }
    if (const NodeDef* d = DefOf(n.type)) return d->out;
    return {};
}

bool ShaderGraph::Connect(int fromNode, int fromPort, int toNode, int toPort) {
    if (fromNode == toNode) return false;
    const SGNode* a = Find(fromNode);
    const SGNode* b = Find(toNode);
    if (!a || !b) return false;
    auto outs = Outputs(*a);
    auto ins = Inputs(*b);
    if (fromPort < 0 || fromPort >= (int)outs.size() || toPort < 0 || toPort >= (int)ins.size()) return false;
    if ((outs[fromPort].dims == 0) != (ins[toPort].dims == 0)) return false;   // textures only into texture inputs
    // No cycles: `toNode` must not feed `fromNode`.
    std::vector<int> stack{fromNode};
    std::set<int> seen;
    while (!stack.empty()) {
        int cur = stack.back();
        stack.pop_back();
        if (cur == toNode) return false;
        if (!seen.insert(cur).second) continue;
        for (auto& e : edges) if (e.toNode == cur) stack.push_back(e.fromNode);
    }
    edges.erase(std::remove_if(edges.begin(), edges.end(), [&](const SGEdge& e) { return e.toNode == toNode && e.toPort == toPort; }), edges.end());
    edges.push_back({fromNode, fromPort, toNode, toPort});
    return true;
}

Json ShaderGraph::ToJson() const {
    Json j = Json::object();
    j["format"] = subgraph ? "prism.shadersubgraph" : "prism.shadergraph";
    j["version"] = 1;
    j["target"] = target;
    j["cull"] = cull;
    j["transparent"] = transparent;
    j["alphaClip"] = alphaClip;
    static const char* kTypes[] = {"Float", "Range", "Int", "Color", "Vector", "Texture"};
    Json props = Json::array();
    for (auto& p : properties)
        props.push_back(Json::object({{"name", p.name}, {"display", p.display}, {"type", kTypes[p.type]},
                                      {"value", Json::array({p.value[0], p.value[1], p.value[2], p.value[3]})}, {"min", p.min}, {"max", p.max},
                                      {"texture", p.texture}}));
    j["properties"] = props;
    Json kws = Json::array();
    for (auto& k : keywords) kws.push_back(Json::object({{"name", k.name}, {"shaderFeature", k.shaderFeature}}));
    j["keywords"] = kws;
    Json ns = Json::array();
    for (auto& n : nodes) ns.push_back(Json::object({{"id", n.id}, {"type", n.type}, {"x", n.x}, {"y", n.y}, {"params", n.params}}));
    j["nodes"] = ns;
    Json es = Json::array();
    for (auto& e : edges) es.push_back(Json::array({e.fromNode, e.fromPort, e.toNode, e.toPort}));
    j["edges"] = es;
    return j;
}

bool ShaderGraph::FromJson(const Json& j, ShaderGraph& g) {
    if (!j.is_object()) return false;
    std::string format = j.value("format", std::string());
    if (format != "prism.shadergraph" && format != "prism.shadersubgraph") return false;
    g = {};
    g.subgraph = format == "prism.shadersubgraph";
    g.target = j.value("target", std::string("Lit"));
    g.cull = j.value("cull", 2);
    g.transparent = j.value("transparent", false);
    g.alphaClip = j.value("alphaClip", false);
    static const char* kTypes[] = {"Float", "Range", "Int", "Color", "Vector", "Texture"};
    if (j.contains("properties"))
        for (auto& p : j["properties"]) {
            SGProperty sp;
            sp.name = p.value("name", std::string());
            sp.display = p.value("display", std::string());
            std::string t = p.value("type", std::string("Float"));
            for (int i = 0; i < 6; ++i) if (t == kTypes[i]) sp.type = (ShaderProperty::Type)i;
            if (p.contains("value")) for (size_t i = 0; i < 4 && i < p["value"].size(); ++i) sp.value[i] = p["value"][i].get<float>();
            sp.min = p.value("min", 0.0f);
            sp.max = p.value("max", 1.0f);
            sp.texture = p.value("texture", std::string("white"));
            g.properties.push_back(sp);
        }
    if (j.contains("keywords"))
        for (auto& k : j["keywords"]) g.keywords.push_back({k.value("name", std::string()), k.value("shaderFeature", false)});
    if (j.contains("nodes"))
        for (auto& n : j["nodes"]) {
            SGNode sn;
            sn.id = n.value("id", 0);
            sn.type = n.value("type", std::string());
            sn.x = n.value("x", 0.0f);
            sn.y = n.value("y", 0.0f);
            if (n.contains("params") && n["params"].is_object()) sn.params = n["params"];
            g.nodes.push_back(sn);
            g.nextId = std::max(g.nextId, sn.id + 1);
        }
    if (j.contains("edges"))
        for (auto& e : j["edges"])
            if (e.is_array() && e.size() == 4) g.edges.push_back({e[0].get<int>(), e[1].get<int>(), e[2].get<int>(), e[3].get<int>()});
    return true;
}

ShaderGraph ShaderGraph::NewGraph(bool subgraph) {
    ShaderGraph g;
    g.subgraph = subgraph;
    int out = g.AddNode(subgraph ? "SubgraphOutput" : "Master", 420, 120);
    if (subgraph) g.Find(out)->params["outputs"] = Json::array({Json::object({{"name", "Out"}, {"dims", 3}})});
    return g;
}

const std::vector<SGNodeType>& ShaderGraphNodeTypes() {
    static std::vector<SGNodeType> types = [] {
        std::map<std::string, std::string> extra = {{"Property", "A property of the graph (material value)"},
                                                    {"Keyword", "Chooses between two values by a keyword (shader variant)"},
                                                    {"Custom Function", "Your HLSL code (inline or from a file)"},
                                                    {"SubGraph", "Calls a .shadersubgraph asset"}};
        std::vector<SGNodeType> v;
        for (auto& d : Library()) {
            if (d.type == "Master" || d.type == "SubgraphOutput") continue;
            v.push_back({d.type, d.category, d.description.empty() ? extra[d.type] : d.description});
        }
        return v;
    }();
    return types;
}

// ================================================================ generation
ShaderGraphOutput GenerateShader(const ShaderGraph& g, const std::string& name, const std::string& path, int previewNode, int previewPort) {
    ShaderGraphOutput out;
    const SGNode* master = nullptr;
    for (auto& n : g.nodes) if (n.type == "Master") master = &n;
    if (g.subgraph) {
        // A sub graph previews its first output as an unlit color.
        for (auto& n : g.nodes) if (n.type == "SubgraphOutput") master = &n;
    }
    if (!master && previewNode < 0) { out.errors.push_back("The graph has no output node"); return out; }

    std::set<std::string> keywords, includes, helpers, defined;
    for (auto& k : g.keywords) keywords.insert(k.name);
    std::string vsFunctions, psFunctions;
    auto makeCtx = [&](bool vertex, std::string& functions) {
        Ctx c;
        c.g = &g;
        c.vertex = vertex;
        c.suffix = vertex ? "_V" : "_F";
        c.inSubgraph = g.subgraph;
        c.errors = &out.errors;
        c.functions = &functions;
        c.definedFunctions = &defined;
        c.keywords = &keywords;
        c.includes = &includes;
        c.helpers = &helpers;
        return c;
    };
    // In a sub graph preview, properties are its inputs: use their default values.
    std::string subDefaults;
    if (g.subgraph)
        for (auto& p : g.properties)
            if (PropDims(p) > 0) subDefaults += "    " + TypeName(PropDims(p)) + " p" + p.name + " = " + Vec(PropDims(p), p.value) + ";\n";

    Ctx vs = makeCtx(true, vsFunctions), ps = makeCtx(false, psFunctions);
    std::string offset = "float3(0, 0, 0)", fragment;
    bool unlit = g.target == "Unlit" || g.subgraph || previewNode >= 0;
    if (previewNode >= 0) {
        const SGNode* pn = g.Find(previewNode);
        auto outs = pn ? g.Outputs(*pn) : std::vector<SGPort>{};
        if (!pn || previewPort >= (int)outs.size()) { out.errors.push_back("Nothing to preview"); return out; }
        if (pn->type == "Master" || pn->type == "SubgraphOutput") return GenerateShader(g, name, path);
        auto vars = EmitNode(ps, previewNode);
        int d = previewPort < (int)ps.dims[previewNode].size() ? ps.dims[previewNode][previewPort] : 1;
        if (d == 0) fragment = "    float3 color = _PrismSGPreviewTexture(" + vars[previewPort] + ");\n";   // a texture: show it
        else fragment = "    float3 color = " + Cast(vars[previewPort], d, 3) + ";\n";
        fragment += "    return float4(ToLinear(color), 1);\n";
    } else if (g.subgraph) {
        auto ins = g.Inputs(*master);
        fragment = "    float3 color = " + (ins.empty() ? std::string("float3(0, 0, 0)") : InputExpr(ps, *master, 0, ins[0], 3)) + ";\n";
        fragment += "    return float4(ToLinear(color), 1);\n";
    } else {
        auto ins = g.Inputs(*master);
        auto idx = [&](const char* n) {
            for (size_t i = 0; i < ins.size(); ++i) if (ins[i].name == n) return (int)i;
            return -1;
        };
        offset = InputExpr(vs, *master, idx("Vertex Offset"), ins[idx("Vertex Offset")], 3);
        std::string alpha = InputExpr(ps, *master, idx("Alpha"), ins[idx("Alpha")], 1);
        std::string clipT = g.alphaClip ? InputExpr(ps, *master, idx("Alpha Clip Threshold"), ins[idx("Alpha Clip Threshold")], 1) : std::string();
        if (unlit) {
            fragment = "    float3 color = ToLinear(saturate(" + InputExpr(ps, *master, idx("Color"), ins[idx("Color")], 3) + ") * tint.rgb);\n";
        } else {
            std::string base = InputExpr(ps, *master, idx("Base Color"), ins[idx("Base Color")], 3);
            std::string nrm = InputExpr(ps, *master, idx("Normal (World)"), ins[idx("Normal (World)")], 3);
            std::string em = InputExpr(ps, *master, idx("Emission"), ins[idx("Emission")], 3);
            std::string spec = InputExpr(ps, *master, idx("Specular"), ins[idx("Specular")], 1);
            std::string shin = InputExpr(ps, *master, idx("Shininess"), ins[idx("Shininess")], 1);
            fragment = "    float3 N = normalize(" + nrm + ");\n    if (!front) N = -N;\n";
            fragment += "    float3 color = PrismLit(ToLinear(saturate(" + base + ") * tint.rgb), N, inp.wpos, " + spec + ", " + shin + ") + ToLinear(max(" + em +
                        ", 0));\n";
        }
        fragment += "    float alpha = " + alpha + " * tint.a;\n";
        if (g.alphaClip) fragment += "    clip(alpha - " + clipT + ");\n";
        fragment += "    color = PrismApplyFog(color, inp.wpos);\n";
        fragment += g.transparent ? "    return float4(color, saturate(alpha));\n" : "    return float4(color, 1);\n";
    }

    std::string s;
    s += "Shader \"" + name + "\"\n";
    s += "Properties {\n";
    if (!g.subgraph)
        for (auto& p : g.properties) s += PropertyLine(p) + "\n";
    s += "}\n";
    static const char* kCull[] = {"Off", "Front", "Back"};
    s += std::string("Cull ") + kCull[std::clamp(g.cull, 0, 2)] + "\n";
    if (g.transparent && previewNode < 0) s += "Blend Alpha\nZWrite Off\nQueue Transparent\n";
    s += "HLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n";
    for (auto& k : keywords) {
        auto it = std::find_if(g.keywords.begin(), g.keywords.end(), [&](const SGKeyword& x) { return x.name == k; });
        s += std::string("#pragma ") + (it != g.keywords.end() && it->shaderFeature ? "shader_feature" : "multi_compile") + " _ " + k + "\n";
    }
    s += "#include \"Prism.hlsl\"\n";
    for (auto& inc : includes) s += "#include \"" + inc + "\"\n";
    s += "// Generated from " + path + "\n";
    s += "struct PrismSGInputs { float3 posOS; float3 wpos; float3 nrm; float3 nrmOS; float2 uv; float4 spos; };\n";
    s += "struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; float2 uv : TEXCOORD2; float4 spos : TEXCOORD3; "
         "float3 posOS : TEXCOORD4; float3 nrmOS : TEXCOORD5; };\n";
    s += "#define _PrismSGPreviewTexture(t) t.Sample(sampler##t, inp.uv).rgb\n";
    if (helpers.count("noise")) s += kNoiseHelpers;
    if (g.subgraph) s += "static const float _prismSGUnused = 0;\n";
    // Vertex stage.
    s += "#define PRISM_SG_SAMPLE(t, uv) t.SampleLevel(sampler##t, uv, 0)\n";
    s += vsFunctions;
    s += "V2F vert(PrismAttributes v) {\n";
    s += "    PrismSGInputs inp;\n    inp.posOS = v.positionOS;\n    inp.nrmOS = v.normalOS;\n    inp.wpos = PrismObjectToWorld(v.positionOS);\n";
    s += "    inp.nrm = PrismObjectToWorldNormal(v.normalOS);\n    inp.uv = v.uv;\n    inp.spos = PrismWorldToClip(inp.wpos);\n";
    s += subDefaults + vs.body;
    s += "    float3 posOS = v.positionOS + " + offset + ";\n";
    s += "    V2F o;\n    o.posOS = posOS;\n    o.nrmOS = v.normalOS;\n    o.wpos = PrismObjectToWorld(posOS);\n    o.pos = PrismWorldToClip(o.wpos);\n";
    s += "    o.nrm = PrismObjectToWorldNormal(v.normalOS);\n    o.uv = v.uv;\n    o.spos = o.pos;\n    return o;\n}\n";
    // Fragment stage.
    s += "#undef PRISM_SG_SAMPLE\n#define PRISM_SG_SAMPLE(t, uv) t.Sample(sampler##t, uv)\n";
    s += psFunctions;
    s += "float4 frag(V2F i, bool front : SV_IsFrontFace) : SV_Target {\n";
    s += "    PrismSGInputs inp;\n    inp.posOS = i.posOS;\n    inp.nrmOS = i.nrmOS;\n    inp.wpos = i.wpos;\n    inp.nrm = normalize(i.nrm);\n";
    s += "    inp.uv = i.uv;\n    inp.spos = i.spos;\n";
    s += subDefaults + ps.body + fragment + "}\nENDHLSL\n";
    out.shaderText = s;
    return out;
}

// ================================================================ node definitions
namespace {

const std::vector<NodeDef>& Library() {
    static std::vector<NodeDef> lib = [] {
        std::vector<NodeDef> v;
        auto add = [&](const char* type, const char* cat, const char* desc, std::vector<SGPort> in, std::vector<SGPort> out, EmitFn e) {
            v.push_back({type, cat, desc, std::move(in), std::move(out), std::move(e)});
        };
        auto param = [](const SGNode& n, const char* key, float def) { return n.params.contains(key) && n.params[key].is_number() ? n.params[key].get<float>() : def; };
        auto vecParam = [](const SGNode& n, int dims, float d0) {
            float vals[4] = {d0, d0, d0, 1};
            if (n.params.contains("value") && n.params["value"].is_array())
                for (size_t i = 0; i < 4 && i < n.params["value"].size(); ++i) vals[i] = n.params["value"][i].get<float>();
            return Vec(dims, vals);
        };
        // ---- input ----
        add("Float", "Input", "A constant number", {}, {P("Out", 1)}, [=](Ctx&, const SGNode& n, auto&, int) { return Out{F(param(n, "value", 0))}; });
        add("Vector 2", "Input", "A constant vector", {}, {P("Out", 2)}, [=](Ctx&, const SGNode& n, auto&, int) { return Out{vecParam(n, 2, 0)}; });
        add("Vector 3", "Input", "A constant vector", {}, {P("Out", 3)}, [=](Ctx&, const SGNode& n, auto&, int) { return Out{vecParam(n, 3, 0)}; });
        add("Vector 4", "Input", "A constant vector", {}, {P("Out", 4)}, [=](Ctx&, const SGNode& n, auto&, int) { return Out{vecParam(n, 4, 0)}; });
        add("Color", "Input", "A constant color", {}, {P("Out", 4)}, [=](Ctx&, const SGNode& n, auto&, int) { return Out{vecParam(n, 4, 1)}; });
        add("Time", "Input", "Seconds since start, and its sine / cosine", {}, {P("Time", 1), P("Sine Time", 1), P("Cosine Time", 1)},
            [](Ctx&, const SGNode&, auto&, int) { return Out{"_Time.y", "sin(_Time.y)", "cos(_Time.y)"}; });
        add("UV", "Input", "Texture coordinates of the mesh", {}, {P("Out", 2)}, [](Ctx&, const SGNode&, auto&, int) { return Out{"inp.uv"}; });
        add("Position", "Input", "Position in world or object space", {}, {P("Out", 3)},
            [](Ctx&, const SGNode& n, auto&, int) { return Out{n.params.value("space", std::string("World")) == "Object" ? "inp.posOS" : "inp.wpos"}; });
        add("Normal", "Input", "Surface normal in world or object space", {}, {P("Out", 3)},
            [](Ctx&, const SGNode& n, auto&, int) { return Out{n.params.value("space", std::string("World")) == "Object" ? "inp.nrmOS" : "inp.nrm"}; });
        add("View Direction", "Input", "World direction from the surface to the camera", {}, {P("Out", 3)},
            [](Ctx&, const SGNode&, auto&, int) { return Out{"normalize(_WorldSpaceCameraPos - inp.wpos)"}; });
        add("Camera Position", "Input", "World position of the camera", {}, {P("Out", 3)}, [](Ctx&, const SGNode&, auto&, int) { return Out{"_WorldSpaceCameraPos"}; });
        add("Screen Position", "Input", "Position on the screen (0..1)", {}, {P("Out", 4)},
            [](Ctx&, const SGNode&, auto&, int) { return Out{"float4(inp.spos.xy / max(inp.spos.w, 1e-5) * float2(0.5, -0.5) + 0.5, 0, 0)"}; });
        add("Fresnel", "Input", "Rim term: (1 - N.V) ^ power", {P("Normal", 3, 0, 0, 0, 0, "normal"), P("View Dir", 3, 0, 0, 0, 0, "viewdir"), P("Power", 1, 1)},
            {P("Out", 1)}, Expr("pow(1.0 - saturate(dot(normalize({0}), normalize({1}))), {2})"));
        // ---- texture ----
        add("Sample Texture 2D", "Texture", "Reads a texture property", {P("Texture", 0), P("UV", 2, 0, 0, 0, 0, "uv")},
            {P("RGBA", 4), P("R", 1), P("G", 1), P("B", 1), P("A", 1)}, [](Ctx& c, const SGNode& n, const std::vector<std::string>& in, int) {
                std::string var = c.prefix + "n" + std::to_string(n.id) + "_tex";
                c.body += "    float4 " + var + " = PRISM_SG_SAMPLE(" + in[0] + ", " + in[1] + ");\n";
                return Out{var, var + ".r", var + ".g", var + ".b", var + ".a"};
            });
        add("Tiling And Offset", "Texture", "uv * tiling + offset", {P("UV", 2, 0, 0, 0, 0, "uv"), P("Tiling", 2, 1, 1), P("Offset", 2)}, {P("Out", 2)},
            Expr("({0} * {1} + {2})"));
        // ---- math ----
        auto bin = [&](const char* type, const char* fmt, const char* desc) { add(type, "Math", desc, {P("A", -1), P("B", -1, 1, 1, 1, 1)}, {P("Out", -1)}, Expr(fmt)); };
        add("Add", "Math", "A + B", {P("A", -1), P("B", -1)}, {P("Out", -1)}, Expr("({0} + {1})"));
        add("Subtract", "Math", "A - B", {P("A", -1, 1, 1, 1, 1), P("B", -1, 1, 1, 1, 1)}, {P("Out", -1)}, Expr("({0} - {1})"));
        bin("Multiply", "({0} * {1})", "A x B");
        bin("Divide", "({0} / {1})", "A / B");
        bin("Power", "pow(abs({0}), {1})", "A to the power B");
        bin("Minimum", "min({0}, {1})", "Smaller of A and B");
        bin("Maximum", "max({0}, {1})", "Larger of A and B");
        bin("Modulo", "fmod({0}, {1})", "Remainder of A / B");
        add("Step", "Math", "1 where In >= Edge", {P("Edge", -1, 0.5f, 0.5f, 0.5f, 0.5f), P("In", -1)}, {P("Out", -1)}, Expr("step({0}, {1})"));
        auto un = [&](const char* type, const char* fmt, const char* desc) { add(type, "Math", desc, {P("In", -1)}, {P("Out", -1)}, Unary(fmt)); };
        un("Absolute", "abs({0})", "|In|");
        un("Negate", "(-({0}))", "-In");
        un("One Minus", "(1.0 - ({0}))", "1 - In");
        un("Saturate", "saturate({0})", "Clamp to 0..1");
        un("Sine", "sin({0})", "Sine");
        un("Cosine", "cos({0})", "Cosine");
        un("Fraction", "frac({0})", "Fractional part");
        un("Floor", "floor({0})", "Round down");
        un("Ceiling", "ceil({0})", "Round up");
        un("Round", "round({0})", "Nearest whole number");
        un("Square Root", "sqrt(max({0}, 0))", "Square root");
        un("Exponential", "exp({0})", "e to the power In");
        un("Log", "log(max({0}, 1e-6))", "Natural logarithm");
        un("Sign", "sign({0})", "-1, 0 or 1");
        un("Reciprocal", "(1.0 / ({0}))", "1 / In");
        un("Normalize", "normalize({0})", "Unit length vector");
        add("Clamp", "Math", "Limit In to Min..Max", {P("In", -1), P("Min", -1), P("Max", -1, 1, 1, 1, 1)}, {P("Out", -1)}, Expr("clamp({0}, {1}, {2})"));
        add("Lerp", "Math", "Blend A to B by T", {P("A", -1), P("B", -1, 1, 1, 1, 1), P("T", -1, 0.5f, 0.5f, 0.5f, 0.5f)}, {P("Out", -1)}, Expr("lerp({0}, {1}, {2})"));
        add("Smoothstep", "Math", "Smooth 0..1 between the edges", {P("Edge1", -1), P("Edge2", -1, 1, 1, 1, 1), P("In", -1)}, {P("Out", -1)},
            Expr("smoothstep({0}, {1}, {2})"));
        add("Remap", "Math", "Maps In from one range to another", {P("In", -1), P("In Min Max", 2, -1, 1), P("Out Min Max", 2, 0, 1)}, {P("Out", -1)},
            Expr("({2}.x + ({0} - {1}.x) * ({2}.y - {2}.x) / ({1}.y - {1}.x))"));
        add("Posterize", "Math", "Quantizes In to Steps levels", {P("In", -1), P("Steps", -1, 4, 4, 4, 4)}, {P("Out", -1)}, Expr("(floor({0} * {1}) / {1})"));
        add("Dot Product", "Math", "A . B", {P("A", 3), P("B", 3, 0, 1, 0)}, {P("Out", 1)}, Expr("dot({0}, {1})"));
        add("Cross Product", "Math", "A x B", {P("A", 3, 1), P("B", 3, 0, 1, 0)}, {P("Out", 3)}, Expr("cross({0}, {1})"));
        add("Length", "Math", "Length of a vector", {P("In", -1)}, {P("Out", 1)}, Expr("length({0})"));
        add("Distance", "Math", "Distance between A and B", {P("A", -1), P("B", -1)}, {P("Out", 1)}, Expr("distance({0}, {1})"));
        add("Reflect", "Math", "Reflects In about Normal", {P("In", 3), P("Normal", 3, 0, 1, 0)}, {P("Out", 3)}, Expr("reflect({0}, normalize({1}))"));
        // ---- channel ----
        add("Split", "Channel", "Separate channels", {P("In", 4)}, {P("R", 1), P("G", 1), P("B", 1), P("A", 1)}, Expr("({0}).x")) ;
        v.back().emit = [](Ctx&, const SGNode&, const std::vector<std::string>& in, int) {
            return Out{"(" + in[0] + ").x", "(" + in[0] + ").y", "(" + in[0] + ").z", "(" + in[0] + ").w"};
        };
        add("Combine", "Channel", "Build a vector from channels", {P("R", 1), P("G", 1), P("B", 1), P("A", 1, 1)}, {P("RGBA", 4), P("RGB", 3), P("RG", 2)},
            [](Ctx&, const SGNode&, const std::vector<std::string>& in, int) {
                return Out{"float4(" + in[0] + ", " + in[1] + ", " + in[2] + ", " + in[3] + ")", "float3(" + in[0] + ", " + in[1] + ", " + in[2] + ")",
                           "float2(" + in[0] + ", " + in[1] + ")"};
            });
        add("Swizzle", "Channel", "Reorders channels (mask such as xyz, zyx, xxxx)", {P("In", 4)}, {P("Out", 3)},
            [](Ctx& c, const SGNode& n, const std::vector<std::string>& in, int) {
                std::string mask = n.params.value("mask", std::string("xyz"));
                if (mask.empty() || mask.size() > 4 || mask.find_first_not_of("xyzwrgba") != std::string::npos) {
                    c.Error("Swizzle: the mask must be 1-4 of xyzw / rgba");
                    mask = "xyz";
                }
                return Out{"(" + in[0] + ")." + mask};
            });
        // ---- utility / procedural ----
        add("Branch", "Utility", "True value where Predicate > 0.5", {P("Predicate", 1, 1), P("True", -1, 1, 1, 1, 1), P("False", -1)}, {P("Out", -1)},
            Expr("(({0}) > 0.5 ? ({1}) : ({2}))"));
        add("Checkerboard", "Procedural", "Two-color checker pattern", {P("UV", 2, 0, 0, 0, 0, "uv"), P("Color A", 3, 0.2f, 0.2f, 0.2f), P("Color B", 3, 0.7f, 0.7f, 0.7f),
                                                                         P("Frequency", 2, 4, 4)},
            {P("Out", 3)}, Expr("lerp({1}, {2}, fmod(abs(floor({0}.x * {3}.x) + floor({0}.y * {3}.y)), 2.0))"));
        add("Simple Noise", "Procedural", "Smooth value noise (0..1)", {P("UV", 2, 0, 0, 0, 0, "uv"), P("Scale", 1, 50)}, {P("Out", 1)},
            Expr("PrismSGSimpleNoise({0}, {1})"));
        add("Gradient Noise", "Procedural", "Perlin-like noise (0..1)", {P("UV", 2, 0, 0, 0, 0, "uv"), P("Scale", 1, 10)}, {P("Out", 1)},
            Expr("PrismSGGradientNoise({0}, {1})"));
        // Inputs/outputs come from the node's settings.
        add("Master", "Output", "The surface: lit or unlit target", {}, {}, nullptr);
        add("SubgraphOutput", "Output", "Outputs of a sub graph", {}, {}, nullptr);
        add("Keyword", "Utility", "", {P("On", -1, 1, 1, 1, 1), P("Off", -1)}, {P("Out", -1)}, nullptr);
        add("Property", "Input", "", {}, {P("Out", 1)}, nullptr);
        add("Custom Function", "Utility", "", {}, {}, nullptr);
        add("SubGraph", "Utility", "", {}, {}, nullptr);
        return v;
    }();
    return lib;
}

}  // namespace

}  // namespace prism
