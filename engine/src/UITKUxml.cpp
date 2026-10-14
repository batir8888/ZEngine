// Prism Engine — UI Toolkit: UXML documents (VisualTreeAsset), style sheet loading and the element factory.
#include <algorithm>
#include <cctype>
#include <cstring>

#include "prism/Assets.h"
#include "prism/UIToolkitControls.h"

namespace prism::uitk {

// ------------------------------------------------------------------ factory
namespace {
std::unordered_map<std::string, ElementFactory>& Factories() {
    static std::unordered_map<std::string, ElementFactory> f;
    return f;
}
}  // namespace

void RegisterElement(const std::string& typeName, ElementFactory f) { Factories()[typeName] = std::move(f); }

std::unique_ptr<VisualElement> CreateElement(const std::string& typeName) {
    RegisterBuiltinElements();
    auto it = Factories().find(typeName);
    if (it == Factories().end()) {
        // Qualified names ("UnityEngine.UIElements.Button") fall back to the last segment.
        size_t dot = typeName.find_last_of('.');
        if (dot != std::string::npos) return CreateElement(typeName.substr(dot + 1));
        return nullptr;
    }
    return it->second();
}

std::vector<std::string> RegisteredElementTypes() {
    RegisterBuiltinElements();
    std::vector<std::string> out;
    for (auto& [k, v] : Factories()) out.push_back(k);
    std::sort(out.begin(), out.end());
    return out;
}

// ------------------------------------------------------------------ paths and caches
std::string ResolveAssetPath(const std::string& base, const std::string& urlIn) {
    std::string url = urlIn;
    size_t q = url.find_first_of("?#");
    if (q != std::string::npos) url.resize(q);
    if (url.rfind("project://database/", 0) == 0) url = url.substr(19);
    if (url.rfind("builtin:", 0) == 0 || url.rfind("resource:", 0) == 0 || url.rfind("file:", 0) == 0) return url;
    if (!url.empty() && url[0] == '/') url = url.substr(1);
    if (url.rfind("Assets/", 0) == 0 || url.rfind("Packages/", 0) == 0 || base.empty()) return url;
    std::string dir = base;
    size_t slash = dir.find_last_of('/');
    dir = slash == std::string::npos ? std::string() : dir.substr(0, slash);
    std::vector<std::string> parts;
    auto push = [&](const std::string& p) {
        size_t i = 0;
        while (i <= p.size()) {
            size_t e = p.find('/', i);
            std::string s = p.substr(i, e == std::string::npos ? std::string::npos : e - i);
            if (s == "..") { if (!parts.empty()) parts.pop_back(); }
            else if (!s.empty() && s != ".") parts.push_back(s);
            if (e == std::string::npos) break;
            i = e + 1;
        }
    };
    push(dir);
    push(url);
    std::string out;
    for (auto& p : parts) out += (out.empty() ? "" : "/") + p;
    return out;
}

namespace {
uint64_t FileStamp(const std::string& projectPath) {
    std::error_code ec;
    auto t = fs::last_write_time(AssetDatabase::Get().AbsolutePath(projectPath), ec);
    return ec ? 0 : (uint64_t)t.time_since_epoch().count();
}
}  // namespace

std::shared_ptr<StyleSheet> LoadStyleSheet(const std::string& path) {
    static std::unordered_map<std::string, std::pair<uint64_t, std::shared_ptr<StyleSheet>>> cache;
    uint64_t stamp = FileStamp(path);
    auto it = cache.find(path);
    if (it != cache.end() && it->second.first == stamp) return it->second.second;
    std::string text;
    if (!ReadTextFile(AssetDatabase::Get().AbsolutePath(path), text)) return nullptr;
    cache[path] = {stamp, nullptr};   // guards @import cycles
    auto sheet = StyleSheet::Parse(text, path);
    for (auto& e : sheet->errors) Log::Warn("{}: {}", path, e);
    cache[path] = {stamp, sheet};
    return sheet;
}

// ------------------------------------------------------------------ XML
namespace {
struct XmlParser {
    const std::string& s;
    size_t i = 0;
    int line = 1;
    std::vector<std::string>& errors;
    XmlParser(const std::string& t, std::vector<std::string>& e) : s(t), errors(e) {}

    void Err(const std::string& m) { errors.push_back("line " + std::to_string(line) + ": " + m); }
    void Adv(size_t n = 1) { for (size_t k = 0; k < n && i < s.size(); ++k) { if (s[i] == '\n') ++line; ++i; } }
    void SkipWs() { while (i < s.size() && std::isspace((unsigned char)s[i])) Adv(); }
    bool StartsWith(const char* p) const { return s.compare(i, std::strlen(p), p) == 0; }
    void SkipTo(const char* p) {
        size_t e = s.find(p, i);
        size_t target = e == std::string::npos ? s.size() : e + std::strlen(p);
        while (i < target) Adv();
    }
    static std::string Unescape(const std::string& v) {
        std::string o;
        for (size_t k = 0; k < v.size(); ++k) {
            if (v[k] != '&') { o += v[k]; continue; }
            size_t semi = v.find(';', k);
            if (semi == std::string::npos) { o += v[k]; continue; }
            std::string ent = v.substr(k + 1, semi - k - 1);
            if (ent == "lt") o += '<';
            else if (ent == "gt") o += '>';
            else if (ent == "amp") o += '&';
            else if (ent == "quot") o += '"';
            else if (ent == "apos") o += '\'';
            else if (!ent.empty() && ent[0] == '#') {
                uint32_t cp = ent.size() > 1 && (ent[1] == 'x' || ent[1] == 'X') ? (uint32_t)std::stoul(ent.substr(2), nullptr, 16)
                                                                                 : (uint32_t)std::stoul(ent.substr(1));
                if (cp < 0x80) o += (char)cp;
                else if (cp < 0x800) { o += (char)(0xC0 | (cp >> 6)); o += (char)(0x80 | (cp & 0x3F)); }
                else { o += (char)(0xE0 | (cp >> 12)); o += (char)(0x80 | ((cp >> 6) & 0x3F)); o += (char)(0x80 | (cp & 0x3F)); }
            } else { o += '&' + ent + ';'; }
            k = semi;
        }
        return o;
    }
    static std::string StripPrefix(const std::string& n) {
        size_t c = n.find(':');
        return c == std::string::npos ? n : n.substr(c + 1);
    }

    // Parses one element at '<'.
    bool Element(VisualTreeAsset::Node& out) {
        out.line = line;
        Adv();   // <
        size_t b = i;
        while (i < s.size() && !std::isspace((unsigned char)s[i]) && s[i] != '>' && s[i] != '/') Adv();
        out.type = StripPrefix(s.substr(b, i - b));
        while (true) {
            SkipWs();
            if (i >= s.size()) { Err("unexpected end in <" + out.type + ">"); return false; }
            if (s[i] == '/') { SkipTo(">"); return true; }
            if (s[i] == '>') { Adv(); break; }
            size_t nb = i;
            while (i < s.size() && s[i] != '=' && !std::isspace((unsigned char)s[i]) && s[i] != '>' && s[i] != '/') Adv();
            std::string name = s.substr(nb, i - nb);
            SkipWs();
            std::string value;
            if (i < s.size() && s[i] == '=') {
                Adv();
                SkipWs();
                char qt = i < s.size() ? s[i] : '"';
                if (qt == '"' || qt == '\'') {
                    Adv();
                    size_t vb = i;
                    while (i < s.size() && s[i] != qt) Adv();
                    value = Unescape(s.substr(vb, i - vb));
                    Adv();
                } else Err("unquoted attribute '" + name + "'");
            }
            if (name.rfind("xmlns", 0) == 0 || name.rfind("xsi:", 0) == 0) continue;
            out.attributes.push_back({name, value});
        }
        // Children and text until </type>.
        while (i < s.size()) {
            if (StartsWith("<!--")) { SkipTo("-->"); continue; }
            if (StartsWith("<![CDATA[")) {
                Adv(9);
                size_t e = s.find("]]>", i);
                out.text += s.substr(i, (e == std::string::npos ? s.size() : e) - i);
                SkipTo("]]>");
                continue;
            }
            if (StartsWith("</")) { SkipTo(">"); return true; }
            if (s[i] == '<') {
                VisualTreeAsset::Node child;
                if (!Element(child)) return false;
                out.children.push_back(std::move(child));
                continue;
            }
            size_t tb = i;
            while (i < s.size() && s[i] != '<') Adv();
            out.text += Unescape(s.substr(tb, i - tb));
        }
        Err("missing </" + out.type + ">");
        return false;
    }
};

std::string Trim(const std::string& t) {
    size_t a = t.find_first_not_of(" \t\r\n"), b = t.find_last_not_of(" \t\r\n");
    return a == std::string::npos ? std::string() : t.substr(a, b - a + 1);
}

const std::string* Attr(const VisualTreeAsset::Node& n, const char* name) {
    for (auto& [k, v] : n.attributes) if (k == name) return &v;
    return nullptr;
}
}  // namespace

std::shared_ptr<VisualTreeAsset> VisualTreeAsset::Parse(const std::string& text, const std::string& path) {
    auto a = std::make_shared<VisualTreeAsset>();
    a->path = path;
    XmlParser p(text, a->errors);
    while (p.i < text.size()) {
        p.SkipWs();
        if (p.StartsWith("<?")) { p.SkipTo("?>"); continue; }
        if (p.StartsWith("<!--")) { p.SkipTo("-->"); continue; }
        if (p.StartsWith("<!")) { p.SkipTo(">"); continue; }
        if (p.i < text.size() && text[p.i] == '<') {
            p.Element(a->root);
            break;
        }
        if (p.i < text.size()) { p.Err("expected an element"); break; }
    }
    if (a->root.type.empty()) a->root.type = "UXML";
    if (a->root.type != "UXML") {
        // A bare element as the document: wrap it.
        Node wrap;
        wrap.type = "UXML";
        wrap.children.push_back(std::move(a->root));
        a->root = std::move(wrap);
    }
    for (auto& c : a->root.children) {
        if (c.type == "Style") {
            if (const std::string* src = Attr(c, "src")) {
                std::string sp = ResolveAssetPath(path, *src);
                if (auto sh = LoadStyleSheet(sp)) a->styleSheets.push_back(sh);
                else a->errors.push_back("style sheet not found: " + sp);
            } else if (!Trim(c.text).empty()) {
                a->styleSheets.push_back(StyleSheet::Parse(c.text, path));
            }
        } else if (c.type == "Template") {
            const std::string* n = Attr(c, "name");
            const std::string* src = Attr(c, "src");
            if (n && src) a->templates[*n] = ResolveAssetPath(path, *src);
        }
    }
    return a;
}

std::shared_ptr<VisualTreeAsset> VisualTreeAsset::Load(const std::string& projectPath) {
    static std::unordered_map<std::string, std::pair<uint64_t, std::shared_ptr<VisualTreeAsset>>> cache;
    uint64_t stamp = FileStamp(projectPath);
    auto it = cache.find(projectPath);
    if (it != cache.end() && it->second.first == stamp) return it->second.second;
    std::string text;
    if (!ReadTextFile(AssetDatabase::Get().AbsolutePath(projectPath), text)) return nullptr;
    auto a = Parse(text, projectPath);
    for (auto& e : a->errors) Log::Warn("{}: {}", projectPath, e);
    cache[projectPath] = {stamp, a};
    return a;
}

namespace {
void ApplyAttributes(VisualElement& e, const VisualTreeAsset::Node& n) {
    for (auto& [k, v] : n.attributes)
        if (k != "template" && !e.SetAttribute(k, v)) {
            // Unknown attributes are kept for scripts (custom elements read them from userJson).
            e.userJson["uxml"][k] = v;
        }
    std::string text = Trim(n.text);
    if (!text.empty() && !Attr(n, "text"))
        if (dynamic_cast<TextElement*>(&e)) e.SetAttribute("text", text);
}

std::unique_ptr<VisualElement> Build(const VisualTreeAsset& asset, const VisualTreeAsset::Node& n, int depth);

void BuildChildren(const VisualTreeAsset& asset, const VisualTreeAsset::Node& n, VisualElement& parent, int depth) {
    for (auto& c : n.children) {
        if (c.type == "Style") {
            if (const std::string* src = Attr(c, "src")) {
                if (auto sh = LoadStyleSheet(ResolveAssetPath(asset.path, *src))) parent.AddStyleSheet(sh);
            } else if (!Trim(c.text).empty()) parent.AddStyleSheet(StyleSheet::Parse(c.text, asset.path));
            continue;
        }
        if (c.type == "Template" || c.type == "AttributeOverrides") continue;
        if (auto e = Build(asset, c, depth + 1)) parent.Add(std::move(e));
    }
}

std::unique_ptr<VisualElement> Build(const VisualTreeAsset& asset, const VisualTreeAsset::Node& n, int depth) {
    if (depth > 64) return nullptr;
    if (n.type == "Instance") {
        auto tc = std::make_unique<TemplateContainer>();
        const std::string* t = Attr(n, "template");
        if (t) {
            tc->templateId = *t;
            auto it = asset.templates.find(*t);
            std::shared_ptr<VisualTreeAsset> sub = it != asset.templates.end() ? VisualTreeAsset::Load(it->second) : nullptr;
            if (sub && sub.get() != &asset) sub->CloneTree(tc.get());
            else Log::Warn("{}: template '{}' not found", asset.path, *t);
        }
        ApplyAttributes(*tc, n);
        for (auto& o : n.children) {
            if (o.type != "AttributeOverrides") continue;
            const std::string* target = Attr(o, "element-name");
            if (!target) continue;
            if (VisualElement* el = tc->Q(*target))
                for (auto& [k, v] : o.attributes) if (k != "element-name") el->SetAttribute(k, v);
        }
        BuildChildren(asset, n, *tc, depth);
        return tc;
    }
    auto e = CreateElement(n.type);
    if (!e) {
        Log::Warn("{}:{}: unknown element type '{}'", asset.path, n.line, n.type);
        e = std::make_unique<VisualElement>();
    }
    ApplyAttributes(*e, n);
    BuildChildren(asset, n, *e, depth);
    return e;
}

void SerializeNode(const VisualTreeAsset::Node& n, int indent, std::string& out) {
    auto esc = [](const std::string& v) {
        std::string o;
        for (char c : v) {
            if (c == '&') o += "&amp;";
            else if (c == '<') o += "&lt;";
            else if (c == '>') o += "&gt;";
            else if (c == '"') o += "&quot;";
            else o += c;
        }
        return o;
    };
    std::string pad((size_t)indent * 4, ' ');
    bool engineType = n.type != "UXML" && n.type != "Style" && n.type != "Template" && n.type != "Instance" && n.type != "AttributeOverrides";
    std::string tag = (n.type == "UXML" ? "ui:" : engineType ? "ui:" : "ui:") + n.type;
    out += pad + "<" + tag;
    if (n.type == "UXML") out += " xmlns:ui=\"UnityEngine.UIElements\" xmlns:uie=\"UnityEditor.UIElements\"";
    for (auto& [k, v] : n.attributes) out += " " + k + "=\"" + esc(v) + "\"";
    std::string text = Trim(n.text);
    if (n.children.empty() && text.empty()) { out += " />\n"; return; }
    out += ">";
    if (!text.empty()) out += esc(text);
    if (!n.children.empty()) {
        out += "\n";
        for (auto& c : n.children) SerializeNode(c, indent + 1, out);
        out += pad;
    }
    out += "</" + tag + ">\n";
}
}  // namespace

VisualElement* VisualTreeAsset::CloneTree(VisualElement* target) const {
    if (!target) return nullptr;
    for (auto& s : styleSheets) target->AddStyleSheet(s);
    VisualElement* first = nullptr;
    for (auto& c : root.children) {
        if (c.type == "Style" || c.type == "Template") continue;
        auto e = Build(*this, c, 0);
        if (!e) continue;
        VisualElement* raw = target->Add(std::move(e));
        if (!first) first = raw;
    }
    return first;
}

std::unique_ptr<VisualElement> VisualTreeAsset::Instantiate() const {
    auto tc = std::make_unique<TemplateContainer>();
    tc->templateId = path;
    CloneTree(tc.get());
    return tc;
}

std::string VisualTreeAsset::Serialize() const {
    std::string out;
    SerializeNode(root, 0, out);
    return out;
}

}  // namespace prism::uitk
