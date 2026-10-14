// Prism Engine — UI Toolkit styles: USS parsing, selector matching, computed styles and transitions.
#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstring>

#include "prism/UIToolkit.h"
#include "prism/UIToolkitInternal.h"

namespace prism::uitk {

// ------------------------------------------------------------------ property table
namespace {
struct PropInfo { const char* name; bool inherited; };
const PropInfo kProps[] = {
    {"display", false}, {"visibility", true}, {"overflow", false}, {"position", false}, {"left", false}, {"top", false},
    {"right", false}, {"bottom", false}, {"width", false}, {"height", false}, {"min-width", false}, {"min-height", false},
    {"max-width", false}, {"max-height", false}, {"flex-direction", false}, {"flex-wrap", false}, {"flex-grow", false},
    {"flex-shrink", false}, {"flex-basis", false}, {"align-items", false}, {"align-self", false}, {"align-content", false},
    {"justify-content", false}, {"margin-left", false}, {"margin-top", false}, {"margin-right", false}, {"margin-bottom", false},
    {"padding-left", false}, {"padding-top", false}, {"padding-right", false}, {"padding-bottom", false},
    {"border-left-width", false}, {"border-top-width", false}, {"border-right-width", false}, {"border-bottom-width", false},
    {"border-left-color", false}, {"border-top-color", false}, {"border-right-color", false}, {"border-bottom-color", false},
    {"border-top-left-radius", false}, {"border-top-right-radius", false}, {"border-bottom-right-radius", false},
    {"border-bottom-left-radius", false}, {"background-color", false}, {"background-image", false},
    {"-unity-background-image-tint-color", false}, {"-unity-background-scale-mode", false}, {"color", true},
    {"font-size", true}, {"-unity-font", true}, {"-unity-font-style", true}, {"-unity-text-align", true}, {"white-space", true},
    {"text-overflow", false}, {"letter-spacing", true}, {"opacity", false}, {"cursor", false}, {"rotate", false},
    {"scale", false}, {"translate", false}, {"transform-origin", false}, {"transition-property", false},
    {"transition-duration", false}, {"transition-timing-function", false}, {"transition-delay", false},
    {"-unity-slice-left", false}, {"-unity-slice-top", false}, {"-unity-slice-right", false}, {"-unity-slice-bottom", false},
};
static_assert(sizeof(kProps) / sizeof(kProps[0]) == (size_t)Prop::Count, "property table out of sync");

bool IsNameChar(char c) { return std::isalnum((unsigned char)c) || c == '-' || c == '_' || (unsigned char)c >= 0x80; }
}  // namespace

const char* PropName(Prop p) { return p < Prop::Count ? kProps[(int)p].name : ""; }
bool PropInherited(Prop p) { return p < Prop::Count && kProps[(int)p].inherited; }
bool PropFromName(const std::string& n, Prop& out) {
    static const std::unordered_map<std::string, Prop> map = [] {
        std::unordered_map<std::string, Prop> m;
        for (int i = 0; i < (int)Prop::Count; ++i) m[kProps[i].name] = (Prop)i;
        return m;
    }();
    auto it = map.find(n);
    if (it == map.end()) return false;
    out = it->second;
    return true;
}

// ------------------------------------------------------------------ geometry helpers
Rect Rect::Intersect(const Rect& o) const {
    float x0 = std::max(x, o.x), y0 = std::max(y, o.y), x1 = std::min(Right(), o.Right()), y1 = std::min(Bottom(), o.Bottom());
    return {x0, y0, std::max(0.0f, x1 - x0), std::max(0.0f, y1 - y0)};
}

Affine Affine::operator*(const Affine& o) const {
    Affine r;
    r.a = a * o.a + c * o.b;
    r.b = b * o.a + d * o.b;
    r.c = a * o.c + c * o.d;
    r.d = b * o.c + d * o.d;
    r.tx = a * o.tx + c * o.ty + tx;
    r.ty = b * o.tx + d * o.ty + ty;
    return r;
}

Affine Affine::Inverse() const {
    float det = a * d - b * c;
    if (std::fabs(det) < 1e-12f) return {};
    float id = 1.0f / det;
    Affine r;
    r.a = d * id;
    r.b = -b * id;
    r.c = -c * id;
    r.d = a * id;
    r.tx = -(r.a * tx + r.c * ty);
    r.ty = -(r.b * tx + r.d * ty);
    return r;
}

Affine Affine::Rotate(float deg) {
    float r = deg * kDeg2Rad, cs = std::cos(r), sn = std::sin(r);
    Affine t;
    t.a = cs;
    t.b = sn;
    t.c = -sn;
    t.d = cs;
    return t;
}

// ------------------------------------------------------------------ tokenizer
namespace {
struct Lexer {
    const std::string& s;
    size_t i = 0;
    int line = 1;
    explicit Lexer(const std::string& t) : s(t) {}
    bool End() const { return i >= s.size(); }
    void SkipWs() {
        while (i < s.size()) {
            if (s[i] == '\n') { ++line; ++i; }
            else if (std::isspace((unsigned char)s[i])) ++i;
            else if (s[i] == '/' && i + 1 < s.size() && s[i + 1] == '*') {
                size_t e = s.find("*/", i + 2);
                for (size_t k = i; k < (e == std::string::npos ? s.size() : e); ++k) if (s[k] == '\n') ++line;
                i = e == std::string::npos ? s.size() : e + 2;
            } else break;
        }
    }
};

// Tokenizes a value until ';' / '}' / ')' (not consumed) at depth 0.
std::vector<Token> TokenizeValue(const std::string& s, size_t& i, char stopAt = 0) {
    std::vector<Token> out;
    auto peek = [&](size_t k) { return k < s.size() ? s[k] : '\0'; };
    while (i < s.size()) {
        char c = s[i];
        if (std::isspace((unsigned char)c)) { ++i; continue; }
        if (c == '/' && peek(i + 1) == '*') { size_t e = s.find("*/", i + 2); i = e == std::string::npos ? s.size() : e + 2; continue; }
        if (c == ';' || c == '}' || c == ')' || (stopAt && c == stopAt)) break;
        if (c == '!') { while (i < s.size() && IsNameChar(s[i]) | (s[i] == '!')) ++i; continue; }   // !important: ignored
        Token t;
        if (c == ',') { t.type = Token::Comma; ++i; out.push_back(t); continue; }
        if (c == '/') { t.type = Token::Slash; ++i; out.push_back(t); continue; }
        if (c == '"' || c == '\'') {
            size_t e = i + 1;
            while (e < s.size() && s[e] != c) { if (s[e] == '\\') ++e; ++e; }
            t.type = Token::String;
            t.text = s.substr(i + 1, e - i - 1);
            i = std::min(e + 1, s.size());
            out.push_back(t);
            continue;
        }
        if (c == '#') {
            size_t e = i + 1;
            while (e < s.size() && std::isxdigit((unsigned char)s[e])) ++e;
            t.type = Token::Hash;
            t.text = s.substr(i + 1, e - i - 1);
            i = e;
            out.push_back(t);
            continue;
        }
        if (std::isdigit((unsigned char)c) || ((c == '-' || c == '+' || c == '.') && (std::isdigit((unsigned char)peek(i + 1)) || peek(i + 1) == '.'))) {
            size_t e = i;
            if (s[e] == '-' || s[e] == '+') ++e;
            while (e < s.size() && (std::isdigit((unsigned char)s[e]) || s[e] == '.')) ++e;
            if (e < s.size() && (s[e] == 'e' || s[e] == 'E') && e + 1 < s.size() && (std::isdigit((unsigned char)s[e + 1]) || s[e + 1] == '-')) {
                e += 2;
                while (e < s.size() && std::isdigit((unsigned char)s[e])) ++e;
            }
            t.num = std::strtof(s.substr(i, e - i).c_str(), nullptr);
            i = e;
            if (i < s.size() && s[i] == '%') { t.type = Token::Percent; ++i; }
            else if (i < s.size() && std::isalpha((unsigned char)s[i])) {
                size_t u = i;
                while (u < s.size() && std::isalpha((unsigned char)s[u])) ++u;
                t.type = Token::Dimension;
                t.text = s.substr(i, u - i);
                i = u;
            } else t.type = Token::Number;
            out.push_back(t);
            continue;
        }
        if (IsNameChar(c)) {
            size_t e = i;
            while (e < s.size() && IsNameChar(s[e])) ++e;
            t.text = s.substr(i, e - i);
            i = e;
            if (i < s.size() && s[i] == '(') {
                ++i;
                t.type = Token::Function;
                std::string lower = t.text;
                std::transform(lower.begin(), lower.end(), lower.begin(), ::tolower);
                t.text = lower;
                if (lower == "url" || lower == "resource") {
                    // Unquoted urls are raw text.
                    while (i < s.size() && std::isspace((unsigned char)s[i])) ++i;
                    if (i < s.size() && s[i] != '"' && s[i] != '\'') {
                        size_t e2 = s.find(')', i);
                        Token a;
                        a.type = Token::String;
                        a.text = s.substr(i, (e2 == std::string::npos ? s.size() : e2) - i);
                        while (!a.text.empty() && std::isspace((unsigned char)a.text.back())) a.text.pop_back();
                        t.args.push_back(a);
                        i = e2 == std::string::npos ? s.size() : e2 + 1;
                        out.push_back(t);
                        continue;
                    }
                }
                t.args = TokenizeValue(s, i);
                if (i < s.size() && s[i] == ')') ++i;
            } else t.type = Token::Ident;
            out.push_back(t);
            continue;
        }
        ++i;   // unknown character
    }
    return out;
}

bool ContainsVar(const std::vector<Token>& v) {
    for (auto& t : v)
        if ((t.type == Token::Function && t.text == "var") || ContainsVar(t.args)) return true;
    return false;
}

uint32_t PseudoFromName(const std::string& n, bool& ok) {
    ok = true;
    if (n == "hover") return kHover;
    if (n == "active") return kActive;
    if (n == "focus") return kFocus;
    if (n == "checked") return kChecked;
    if (n == "disabled") return kDisabled;
    if (n == "root") return kRoot;
    if (n == "selected") return kSelected;
    if (n == "inactive") return kInactive;
    ok = n == "enabled";
    return 0;
}

bool ParseSelector(const std::string& text, ComplexSelector& out, std::string& err) {
    out = {};
    size_t i = 0;
    SimpleSelector cur;
    bool have = false;
    char pendingComb = 0;
    auto flush = [&]() {
        if (!have) return;
        if (!out.parts.empty()) out.combinators.push_back(pendingComb ? pendingComb : ' ');
        out.parts.push_back(cur);
        cur = {};
        have = false;
        pendingComb = 0;
    };
    while (i < text.size()) {
        char c = text[i];
        if (std::isspace((unsigned char)c)) {
            flush();
            ++i;
            continue;
        }
        if (c == '>') {
            flush();
            pendingComb = '>';
            ++i;
            continue;
        }
        auto readName = [&](size_t from) {
            size_t e = from;
            while (e < text.size() && IsNameChar(text[e])) ++e;
            return e;
        };
        if (c == '*') { cur.any = true; have = true; ++i; continue; }
        if (c == '.' || c == '#' || c == ':') {
            size_t e = readName(i + 1);
            std::string n = text.substr(i + 1, e - i - 1);
            if (n.empty()) { err = "bad selector '" + text + "'"; return false; }
            if (c == '.') cur.classes.push_back(n);
            else if (c == '#') cur.id = n;
            else {
                bool ok = true;
                if (n == "not" && e < text.size() && text[e] == '(') {
                    size_t close = text.find(')', e);
                    std::string inner = text.substr(e + 1, close == std::string::npos ? std::string::npos : close - e - 1);
                    if (!inner.empty() && inner[0] == ':') inner = inner.substr(1);
                    uint32_t ps = PseudoFromName(inner, ok);
                    if (inner == "enabled") cur.pseudo |= kDisabled;   // :not(:enabled)
                    else cur.notPseudo |= ps;
                    e = close == std::string::npos ? text.size() : close + 1;
                } else {
                    uint32_t ps = PseudoFromName(n, ok);
                    if (!ok) { err = "unknown pseudo-class ':" + n + "'"; return false; }
                    if (n == "enabled") cur.notPseudo |= kDisabled;
                    else cur.pseudo |= ps;
                }
            }
            have = true;
            i = e;
            continue;
        }
        if (IsNameChar(c)) {
            size_t e = readName(i);
            cur.type = text.substr(i, e - i);
            have = true;
            i = e;
            continue;
        }
        err = std::string("unexpected '") + c + "' in selector";
        return false;
    }
    flush();
    if (out.parts.empty()) { err = "empty selector"; return false; }
    int ids = 0, cls = 0, types = 0;
    for (auto& p : out.parts) {
        ids += p.id.empty() ? 0 : 1;
        cls += (int)p.classes.size() + std::popcount(p.pseudo) + std::popcount(p.notPseudo);
        types += p.type.empty() ? 0 : 1;
    }
    out.specificity = ids * 100 + cls * 10 + types;
    uint32_t ancestorPseudo = 0;
    for (size_t k = 0; k + 1 < out.parts.size(); ++k) ancestorPseudo |= out.parts[k].pseudo | out.parts[k].notPseudo;
    if (ancestorPseudo) NoteAncestorPseudo(ancestorPseudo);
    return true;
}

void ParseDeclBlock(const std::string& s, size_t& i, std::vector<Declaration>& out, std::vector<std::string>* errors, int& line) {
    while (i < s.size()) {
        while (i < s.size() && (std::isspace((unsigned char)s[i]) || s[i] == ';')) { if (s[i] == '\n') ++line; ++i; }
        if (i + 1 < s.size() && s[i] == '/' && s[i + 1] == '*') { size_t e = s.find("*/", i + 2); i = e == std::string::npos ? s.size() : e + 2; continue; }
        if (i >= s.size() || s[i] == '}') return;
        size_t colon = s.find(':', i);
        size_t stop = s.find_first_of(";}", i);
        if (colon == std::string::npos || (stop != std::string::npos && stop < colon)) {
            if (errors) errors->push_back("line " + std::to_string(line) + ": expected 'property: value'");
            i = stop == std::string::npos ? s.size() : stop;
            continue;
        }
        std::string name = s.substr(i, colon - i);
        while (!name.empty() && std::isspace((unsigned char)name.back())) name.pop_back();
        for (char& ch : name) if (!name.starts_with("--")) ch = (char)std::tolower((unsigned char)ch);
        i = colon + 1;
        size_t before = i;
        Declaration d;
        d.name = name;
        d.value = TokenizeValue(s, i);
        for (size_t k = before; k < i; ++k) if (s[k] == '\n') ++line;
        while (i < s.size() && s[i] == ')') ++i;   // stray ')'
        d.hasVar = ContainsVar(d.value);
        if (!name.starts_with("--")) {
            Prop p;
            static const char* kShorthands[] = {"margin", "padding", "border-width", "border-color", "border-radius", "flex",
                                                "border", "transition", "background", "-unity-slice", "border-left", "border-right",
                                                "border-top", "border-bottom"};
            bool shorthand = std::find_if(std::begin(kShorthands), std::end(kShorthands), [&](const char* n) { return name == n; }) != std::end(kShorthands);
            if (PropFromName(name, p)) d.prop = p;
            else if (!shorthand && errors) errors->push_back("line " + std::to_string(line) + ": unknown property '" + name + "'");
            if (!shorthand && d.prop == Prop::Count) continue;
        }
        out.push_back(std::move(d));
    }
}
}  // namespace

std::vector<Declaration> ParseDeclarations(const std::string& text, std::vector<std::string>* errors) {
    std::vector<Declaration> out;
    size_t i = 0;
    int line = 1;
    ParseDeclBlock(text, i, out, errors, line);
    return out;
}

std::shared_ptr<StyleSheet> StyleSheet::Parse(const std::string& text, const std::string& path) {
    auto sheet = std::make_shared<StyleSheet>();
    sheet->path = path;
    Lexer lx(text);
    while (true) {
        lx.SkipWs();
        if (lx.End()) break;
        if (text[lx.i] == '@') {
            size_t e = text.find(';', lx.i);
            std::string at = text.substr(lx.i, (e == std::string::npos ? text.size() : e) - lx.i);
            if (at.rfind("@import", 0) == 0) {
                size_t k = 7;
                auto toks = TokenizeValue(at, k);
                std::string url;
                for (auto& t : toks) {
                    if (t.type == Token::String) url = t.text;
                    if (t.type == Token::Function && !t.args.empty()) url = t.args[0].text;
                }
                if (!url.empty()) sheet->imports.push_back(ResolveAssetPath(path, url));
            }
            lx.i = e == std::string::npos ? text.size() : e + 1;
            continue;
        }
        size_t brace = text.find('{', lx.i);
        if (brace == std::string::npos) {
            sheet->errors.push_back("line " + std::to_string(lx.line) + ": expected '{'");
            break;
        }
        std::string selText = text.substr(lx.i, brace - lx.i);
        int ruleLine = lx.line;
        for (char ch : selText) if (ch == '\n') ++lx.line;
        StyleRule rule;
        rule.line = ruleLine;
        size_t start = 0;
        while (start <= selText.size()) {
            size_t comma = selText.find(',', start);
            std::string one = selText.substr(start, comma == std::string::npos ? std::string::npos : comma - start);
            size_t a = one.find_first_not_of(" \t\r\n"), b = one.find_last_not_of(" \t\r\n");
            if (a != std::string::npos) {
                ComplexSelector cs;
                std::string err;
                if (ParseSelector(one.substr(a, b - a + 1), cs, err)) rule.selectors.push_back(std::move(cs));
                else sheet->errors.push_back("line " + std::to_string(ruleLine) + ": " + err);
            }
            if (comma == std::string::npos) break;
            start = comma + 1;
        }
        lx.i = brace + 1;
        ParseDeclBlock(text, lx.i, rule.declarations, &sheet->errors, lx.line);
        if (lx.i < text.size() && text[lx.i] == '}') ++lx.i;
        if (!rule.selectors.empty()) sheet->rules.push_back(std::move(rule));
    }
    for (const std::string& imp : sheet->imports)
        if (auto s = LoadStyleSheet(imp)) sheet->importedSheets.push_back(s);
    return sheet;
}

// ------------------------------------------------------------------ value helpers
namespace {
const std::unordered_map<std::string, Color>& NamedColors() {
    static const std::unordered_map<std::string, Color> m = {
        {"transparent", {0, 0, 0, 0}}, {"clear", {0, 0, 0, 0}}, {"black", {0, 0, 0, 1}}, {"white", {1, 1, 1, 1}},
        {"red", {1, 0, 0, 1}}, {"green", {0, 0.5f, 0, 1}}, {"lime", {0, 1, 0, 1}}, {"blue", {0, 0, 1, 1}},
        {"yellow", {1, 1, 0, 1}}, {"cyan", {0, 1, 1, 1}}, {"aqua", {0, 1, 1, 1}}, {"magenta", {1, 0, 1, 1}},
        {"fuchsia", {1, 0, 1, 1}}, {"gray", {0.5f, 0.5f, 0.5f, 1}}, {"grey", {0.5f, 0.5f, 0.5f, 1}},
        {"orange", {1, 0.647f, 0, 1}}, {"purple", {0.5f, 0, 0.5f, 1}}, {"silver", {0.753f, 0.753f, 0.753f, 1}},
        {"navy", {0, 0, 0.5f, 1}}, {"teal", {0, 0.5f, 0.5f, 1}}, {"maroon", {0.5f, 0, 0, 1}}, {"olive", {0.5f, 0.5f, 0, 1}},
        {"darkgray", {0.663f, 0.663f, 0.663f, 1}}, {"lightgray", {0.827f, 0.827f, 0.827f, 1}}, {"pink", {1, 0.753f, 0.796f, 1}},
    };
    return m;
}

float Hex(const std::string& s, size_t i, size_t n) { return (float)std::stoul(s.substr(i, n), nullptr, 16) / (n == 1 ? 15.0f : 255.0f); }
}  // namespace

bool TokenToColor(const Token& t, Color& out) {
    if (t.type == Token::Hash) {
        const std::string& h = t.text;
        if (h.size() == 3 || h.size() == 4) {
            out = {Hex(h, 0, 1), Hex(h, 1, 1), Hex(h, 2, 1), h.size() == 4 ? Hex(h, 3, 1) : 1.0f};
            return true;
        }
        if (h.size() == 6 || h.size() == 8) {
            out = {Hex(h, 0, 2), Hex(h, 2, 2), Hex(h, 4, 2), h.size() == 8 ? Hex(h, 6, 2) : 1.0f};
            return true;
        }
        return false;
    }
    if (t.type == Token::Ident) {
        std::string l = t.text;
        std::transform(l.begin(), l.end(), l.begin(), ::tolower);
        auto it = NamedColors().find(l);
        if (it == NamedColors().end()) return false;
        out = it->second;
        return true;
    }
    if (t.type == Token::Function && (t.text == "rgb" || t.text == "rgba")) {
        float v[4] = {0, 0, 0, 1};
        int n = 0;
        for (auto& a : t.args) {
            if (n >= 4) break;
            if (a.type == Token::Number) v[n++] = a.num;
            else if (a.type == Token::Percent) v[n++] = a.num * (n < 3 ? 2.55f : 0.01f);
        }
        if (n < 3) return false;
        out = {v[0] / 255.0f, v[1] / 255.0f, v[2] / 255.0f, std::clamp(v[3], 0.0f, 1.0f)};
        return true;
    }
    return false;
}

bool TokenToLength(const Token& t, Length& out) {
    if (t.type == Token::Number) { out = Length::Px(t.num); return true; }
    if (t.type == Token::Percent) { out = Length::Pct(t.num); return true; }
    if (t.type == Token::Dimension) {
        if (t.text == "px") { out = Length::Px(t.num); return true; }
        if (t.text == "em") { out = Length::Px(t.num * 12); return true; }   // approximation
        return false;
    }
    if (t.type == Token::Ident) {
        if (t.text == "auto") { out = Length::Auto(); return true; }
        if (t.text == "none") { out = {0, Unit::None}; return true; }
        if (t.text == "initial") { out = {}; return true; }
    }
    return false;
}

namespace {
float TokenTime(const Token& t) {
    if (t.type == Token::Dimension) return t.text == "ms" ? t.num / 1000.0f : t.num;
    return t.type == Token::Number ? t.num : 0.0f;
}

float TokenAngle(const Token& t) {
    if (t.type == Token::Dimension) {
        if (t.text == "rad") return t.num * kRad2Deg;
        if (t.text == "turn") return t.num * 360.0f;
        if (t.text == "grad") return t.num * 0.9f;
    }
    return t.num;
}

std::string UrlOf(const Token& t, const std::string& base) {
    if (t.type == Token::Function && (t.text == "url" || t.text == "resource") && !t.args.empty()) {
        std::string u = t.args[0].text;
        if (t.text == "resource") return u.rfind("builtin:", 0) == 0 ? u : "resource:" + u;
        return ResolveAssetPath(base, u);
    }
    if (t.type == Token::String) return ResolveAssetPath(base, t.text);
    return "";
}

Align ToAlign(const std::string& v, Align def) {
    if (v == "auto") return Align::Auto;
    if (v == "flex-start") return Align::FlexStart;
    if (v == "center") return Align::Center;
    if (v == "flex-end") return Align::FlexEnd;
    if (v == "stretch") return Align::Stretch;
    if (v == "space-between") return Align::SpaceBetween;
    if (v == "space-around") return Align::SpaceAround;
    if (v == "space-evenly") return Align::SpaceEvenly;
    if (v == "baseline") return Align::Baseline;
    return def;
}

// Splits a token list at commas.
std::vector<std::vector<Token>> SplitComma(const std::vector<Token>& v) {
    std::vector<std::vector<Token>> out(1);
    for (auto& t : v) {
        if (t.type == Token::Comma) out.emplace_back();
        else out.back().push_back(t);
    }
    return out;
}

// var() substitution (recursive, bounded).
void SubstituteVars(const std::vector<Token>& in, const std::unordered_map<std::string, std::vector<Token>>* vars, std::vector<Token>& out, int depth = 0) {
    for (const Token& t : in) {
        if (t.type == Token::Function && t.text == "var" && !t.args.empty()) {
            std::string name = t.args[0].text;
            const std::vector<Token>* v = nullptr;
            if (vars) {
                auto it = vars->find(name);
                if (it != vars->end()) v = &it->second;
            }
            if (v && depth < 8) SubstituteVars(*v, vars, out, depth + 1);
            else {
                // Fallback after the first comma.
                bool after = false;
                std::vector<Token> fb;
                for (size_t k = 1; k < t.args.size(); ++k) {
                    if (!after && t.args[k].type == Token::Comma) { after = true; continue; }
                    if (after) fb.push_back(t.args[k]);
                }
                SubstituteVars(fb, vars, out, depth + 1);
            }
            continue;
        }
        if (t.type == Token::Function && !t.args.empty() && ContainsVar(t.args)) {
            Token f = t;
            f.args.clear();
            SubstituteVars(t.args, vars, f.args, depth + 1);
            out.push_back(std::move(f));
            continue;
        }
        out.push_back(t);
    }
}

// Expands 1-4 values to (top, right, bottom, left) and returns them as (left, top, right, bottom).
template <class T> bool Box4(const std::vector<Token>& v, T out[4], bool (*conv)(const Token&, T&)) {
    std::vector<T> vals;
    for (auto& t : v) {
        T x;
        if (!conv(t, x)) return false;
        vals.push_back(x);
    }
    if (vals.empty() || vals.size() > 4) return false;
    T top = vals[0], right = vals.size() > 1 ? vals[1] : top, bottom = vals.size() > 2 ? vals[2] : top, left = vals.size() > 3 ? vals[3] : right;
    out[0] = left;
    out[1] = top;
    out[2] = right;
    out[3] = bottom;
    return true;
}
bool FloatConv(const Token& t, float& f) {
    if (t.type == Token::Number || (t.type == Token::Dimension && t.text == "px")) { f = t.num; return true; }
    return false;
}
}  // namespace

// ------------------------------------------------------------------ applying declarations
void ApplyProperty(ComputedStyle& s, const std::string& name, Prop prop, const std::vector<Token>& v, const std::string& base,
                   const ComputedStyle* parent) {
    if (v.empty()) return;
    const Token& t0 = v[0];
    std::string kw = t0.type == Token::Ident ? t0.text : std::string();
    if (kw == "initial" || kw == "unset") {
        ComputedStyle def;
        if (prop != Prop::Count) {
            // Restore one property from the defaults (inherit for inherited ones).
            const ComputedStyle& src = (PropInherited(prop) && parent) ? *parent : def;
            std::vector<Token> none;
            CopyProperty(s, src, prop);
        }
        return;
    }
    if (kw == "inherit" && parent && prop != Prop::Count) { CopyProperty(s, *parent, prop); return; }
    Length L;
    Color C;
    if (prop == Prop::Count) {
        // Shorthands.
        if (name == "margin" || name == "padding") {
            Length b[4];
            if (Box4<Length>(v, b, TokenToLength)) for (int i = 0; i < 4; ++i) (name == "margin" ? s.margin : s.padding)[i] = b[i];
        } else if (name == "border-width") {
            float b[4];
            if (Box4<float>(v, b, FloatConv)) for (int i = 0; i < 4; ++i) s.borderWidth[i] = b[i];
        } else if (name == "border-color") {
            Color b[4];
            if (Box4<Color>(v, b, TokenToColor)) for (int i = 0; i < 4; ++i) s.borderColor[i] = b[i];
        } else if (name == "border-radius") {
            Length b[4];   // (top-left, top-right, bottom-right, bottom-left) from 1-4 values
            std::vector<Length> vals;
            for (auto& t : v) if (TokenToLength(t, L)) vals.push_back(L);
            if (!vals.empty()) {
                b[0] = vals[0];
                b[1] = vals.size() > 1 ? vals[1] : vals[0];
                b[2] = vals.size() > 2 ? vals[2] : vals[0];
                b[3] = vals.size() > 3 ? vals[3] : b[1];
                for (int i = 0; i < 4; ++i) s.radius[i] = b[i];
            }
        } else if (name == "-unity-slice") {
            float b[4];
            if (Box4<float>(v, b, FloatConv)) for (int i = 0; i < 4; ++i) s.slice[i] = b[i];
        } else if (name == "border" || name == "border-left" || name == "border-top" || name == "border-right" || name == "border-bottom") {
            int side = name == "border-left" ? 0 : name == "border-top" ? 1 : name == "border-right" ? 2 : name == "border-bottom" ? 3 : -1;
            for (auto& t : v) {
                float w;
                if (FloatConv(t, w)) { for (int i = 0; i < 4; ++i) if (side < 0 || side == i) s.borderWidth[i] = w; }
                else if (TokenToColor(t, C)) { for (int i = 0; i < 4; ++i) if (side < 0 || side == i) s.borderColor[i] = C; }
            }
        } else if (name == "flex") {
            if (kw == "none") { s.flexGrow = 0; s.flexShrink = 0; s.flexBasis = Length::Auto(); }
            else if (kw == "auto") { s.flexGrow = 1; s.flexShrink = 1; s.flexBasis = Length::Auto(); }
            else {
                int n = 0;
                for (auto& t : v) {
                    if (t.type == Token::Number && n == 0) { s.flexGrow = t.num; s.flexShrink = 1; s.flexBasis = Length::Pct(0); ++n; }
                    else if (t.type == Token::Number && n == 1) { s.flexShrink = t.num; ++n; }
                    else if (TokenToLength(t, L)) s.flexBasis = L;
                }
            }
        } else if (name == "transition") {
            s.transitionProperty.clear();
            s.transitionDuration.clear();
            s.transitionDelay.clear();
            s.transitionEase.clear();
            for (auto& part : SplitComma(v)) {
                std::string p = "all";
                float dur = 0, delay = 0;
                int times = 0;
                Ease e = Ease::Ease;
                for (auto& t : part) {
                    if (t.type == Token::Ident) {
                        if (t.text == "linear") e = Ease::Linear;
                        else if (t.text == "ease") e = Ease::Ease;
                        else if (t.text == "ease-in") e = Ease::EaseIn;
                        else if (t.text == "ease-out") e = Ease::EaseOut;
                        else if (t.text == "ease-in-out") e = Ease::EaseInOut;
                        else p = t.text;
                    } else if (t.type == Token::Dimension || t.type == Token::Number) {
                        (times++ == 0 ? dur : delay) = TokenTime(t);
                    }
                }
                s.transitionProperty.push_back(p);
                s.transitionDuration.push_back(dur);
                s.transitionDelay.push_back(delay);
                s.transitionEase.push_back(e);
            }
        } else if (name == "background") {
            for (auto& t : v)
                if (TokenToColor(t, C)) s.background = C;
                else if (t.type == Token::Function) s.backgroundImage = UrlOf(t, base);
        }
        return;
    }
    auto len = [&](Length& dst) { if (TokenToLength(t0, L)) dst = L; };
    auto col = [&](Color& dst) { if (TokenToColor(t0, C)) dst = C; };
    auto num = [&](float& dst) { if (t0.type == Token::Number || t0.type == Token::Dimension || t0.type == Token::Percent) dst = t0.num; };
    switch (prop) {
        case Prop::Display: s.displayNone = kw == "none"; break;
        case Prop::Visibility: s.hidden = kw == "hidden"; break;
        case Prop::Overflow: s.overflowHidden = kw == "hidden" || kw == "scroll"; break;
        case Prop::Position: s.absolute = kw == "absolute"; break;
        case Prop::Left: len(s.left); break;
        case Prop::Top: len(s.top); break;
        case Prop::Right: len(s.right); break;
        case Prop::Bottom: len(s.bottom); break;
        case Prop::Width: len(s.width); break;
        case Prop::Height: len(s.height); break;
        case Prop::MinWidth: len(s.minWidth); break;
        case Prop::MinHeight: len(s.minHeight); break;
        case Prop::MaxWidth: len(s.maxWidth); break;
        case Prop::MaxHeight: len(s.maxHeight); break;
        case Prop::FlexDirection:
            s.flexDirection = kw == "row" ? 0 : kw == "row-reverse" ? 1 : kw == "column-reverse" ? 3 : 2;
            break;
        case Prop::FlexWrap: s.flexWrap = kw == "wrap" ? 1 : kw == "wrap-reverse" ? 2 : 0; break;
        case Prop::FlexGrow: num(s.flexGrow); break;
        case Prop::FlexShrink: num(s.flexShrink); break;
        case Prop::FlexBasis: len(s.flexBasis); break;
        case Prop::AlignItems: s.alignItems = ToAlign(kw, s.alignItems); break;
        case Prop::AlignSelf: s.alignSelf = ToAlign(kw, s.alignSelf); break;
        case Prop::AlignContent: s.alignContent = ToAlign(kw, s.alignContent); break;
        case Prop::JustifyContent: s.justifyContent = ToAlign(kw, s.justifyContent); break;
        case Prop::MarginLeft: case Prop::MarginTop: case Prop::MarginRight: case Prop::MarginBottom:
            len(s.margin[(int)prop - (int)Prop::MarginLeft]); break;
        case Prop::PaddingLeft: case Prop::PaddingTop: case Prop::PaddingRight: case Prop::PaddingBottom:
            len(s.padding[(int)prop - (int)Prop::PaddingLeft]); break;
        case Prop::BorderLeftWidth: case Prop::BorderTopWidth: case Prop::BorderRightWidth: case Prop::BorderBottomWidth:
            num(s.borderWidth[(int)prop - (int)Prop::BorderLeftWidth]); break;
        case Prop::BorderLeftColor: case Prop::BorderTopColor: case Prop::BorderRightColor: case Prop::BorderBottomColor:
            col(s.borderColor[(int)prop - (int)Prop::BorderLeftColor]); break;
        case Prop::BorderTopLeftRadius: case Prop::BorderTopRightRadius: case Prop::BorderBottomRightRadius: case Prop::BorderBottomLeftRadius:
            len(s.radius[(int)prop - (int)Prop::BorderTopLeftRadius]); break;
        case Prop::BackgroundColor: col(s.background); break;
        case Prop::BackgroundImage: s.backgroundImage = kw == "none" ? std::string() : UrlOf(t0, base); break;
        case Prop::BackgroundImageTint: col(s.imageTint); break;
        case Prop::BackgroundScaleMode: s.scaleMode = kw == "scale-and-crop" ? 1 : kw == "scale-to-fit" ? 2 : 0; break;
        case Prop::Color: col(s.color); break;
        case Prop::FontSize: if (TokenToLength(t0, L)) s.fontSize = L.unit == Unit::Percent && parent ? parent->fontSize * L.v * 0.01f : L.v; break;
        case Prop::Font: s.font = UrlOf(t0, base); break;
        case Prop::FontStyle: s.fontStyle = kw == "bold" ? 1 : kw == "italic" ? 2 : kw == "bold-and-italic" ? 3 : 0; break;
        case Prop::TextAlign: {
            static const char* kA[] = {"upper-left", "upper-center", "upper-right", "middle-left", "middle-center", "middle-right",
                                       "lower-left", "lower-center", "lower-right"};
            for (int i = 0; i < 9; ++i) if (kw == kA[i]) s.textAlign = (TextAnchor)i;
            break;
        }
        case Prop::WhiteSpace: s.noWrap = kw == "nowrap"; break;
        case Prop::TextOverflow: s.ellipsis = kw == "ellipsis"; break;
        case Prop::LetterSpacing: num(s.letterSpacing); break;
        case Prop::Opacity: num(s.opacity); break;
        case Prop::Cursor: {
            static const std::pair<const char*, Cursor> kC[] = {
                {"arrow", Cursor::Arrow}, {"text", Cursor::Text}, {"resize-horizontal", Cursor::ResizeHorizontal},
                {"resize-vertical", Cursor::ResizeVertical}, {"link", Cursor::Link}, {"pointer", Cursor::Link},
                {"move-arrow", Cursor::Move}, {"not-allowed", Cursor::NotAllowed}, {"resize-up-left", Cursor::ResizeUpLeft},
                {"resize-up-right", Cursor::ResizeUpRight}};
            for (auto& [n, c] : kC) if (kw == n) s.cursor = c;
            break;
        }
        case Prop::Rotate: s.rotate = kw == "none" ? 0 : TokenAngle(t0); break;
        case Prop::Scale:
            if (kw == "none") s.scale = {1, 1};
            else { s.scale.x = t0.num; s.scale.y = v.size() > 1 ? v[1].num : t0.num; }
            break;
        case Prop::Translate:
            if (kw == "none") { s.translate[0] = s.translate[1] = Length{}; }
            else { TokenToLength(t0, s.translate[0]); if (v.size() > 1) TokenToLength(v[1], s.translate[1]); }
            break;
        case Prop::TransformOrigin: {
            auto kwLen = [](const Token& t, Length& l) {
                if (t.type == Token::Ident) {
                    if (t.text == "left" || t.text == "top") { l = Length::Pct(0); return true; }
                    if (t.text == "center") { l = Length::Pct(50); return true; }
                    if (t.text == "right" || t.text == "bottom") { l = Length::Pct(100); return true; }
                }
                return TokenToLength(t, l);
            };
            kwLen(t0, s.origin[0]);
            if (v.size() > 1) kwLen(v[1], s.origin[1]);
            break;
        }
        case Prop::TransitionProperty:
            s.transitionProperty.clear();
            for (auto& part : SplitComma(v)) if (!part.empty()) s.transitionProperty.push_back(part[0].text);
            break;
        case Prop::TransitionDuration:
        case Prop::TransitionDelay: {
            auto& dst = prop == Prop::TransitionDuration ? s.transitionDuration : s.transitionDelay;
            dst.clear();
            for (auto& part : SplitComma(v)) if (!part.empty()) dst.push_back(TokenTime(part[0]));
            break;
        }
        case Prop::TransitionTimingFunction:
            s.transitionEase.clear();
            for (auto& part : SplitComma(v)) {
                std::string e = part.empty() ? "" : part[0].text;
                s.transitionEase.push_back(e == "linear" ? Ease::Linear : e == "ease-in" ? Ease::EaseIn : e == "ease-out" ? Ease::EaseOut
                                                         : e == "ease-in-out" ? Ease::EaseInOut : Ease::Ease);
            }
            break;
        case Prop::SliceLeft: case Prop::SliceTop: case Prop::SliceRight: case Prop::SliceBottom:
            num(s.slice[(int)prop - (int)Prop::SliceLeft]); break;
        default: break;
    }
}

void CopyProperty(ComputedStyle& d, const ComputedStyle& s, Prop p) {
    switch (p) {
        case Prop::Display: d.displayNone = s.displayNone; break;
        case Prop::Visibility: d.hidden = s.hidden; break;
        case Prop::Overflow: d.overflowHidden = s.overflowHidden; break;
        case Prop::Position: d.absolute = s.absolute; break;
        case Prop::Left: d.left = s.left; break;
        case Prop::Top: d.top = s.top; break;
        case Prop::Right: d.right = s.right; break;
        case Prop::Bottom: d.bottom = s.bottom; break;
        case Prop::Width: d.width = s.width; break;
        case Prop::Height: d.height = s.height; break;
        case Prop::MinWidth: d.minWidth = s.minWidth; break;
        case Prop::MinHeight: d.minHeight = s.minHeight; break;
        case Prop::MaxWidth: d.maxWidth = s.maxWidth; break;
        case Prop::MaxHeight: d.maxHeight = s.maxHeight; break;
        case Prop::FlexDirection: d.flexDirection = s.flexDirection; break;
        case Prop::FlexWrap: d.flexWrap = s.flexWrap; break;
        case Prop::FlexGrow: d.flexGrow = s.flexGrow; break;
        case Prop::FlexShrink: d.flexShrink = s.flexShrink; break;
        case Prop::FlexBasis: d.flexBasis = s.flexBasis; break;
        case Prop::AlignItems: d.alignItems = s.alignItems; break;
        case Prop::AlignSelf: d.alignSelf = s.alignSelf; break;
        case Prop::AlignContent: d.alignContent = s.alignContent; break;
        case Prop::JustifyContent: d.justifyContent = s.justifyContent; break;
        case Prop::Color: d.color = s.color; break;
        case Prop::FontSize: d.fontSize = s.fontSize; break;
        case Prop::Font: d.font = s.font; break;
        case Prop::FontStyle: d.fontStyle = s.fontStyle; break;
        case Prop::TextAlign: d.textAlign = s.textAlign; break;
        case Prop::WhiteSpace: d.noWrap = s.noWrap; break;
        case Prop::LetterSpacing: d.letterSpacing = s.letterSpacing; break;
        case Prop::BackgroundColor: d.background = s.background; break;
        case Prop::Opacity: d.opacity = s.opacity; break;
        default: {
            float v[4];
            if (GetAnimatable(s, p, v)) SetAnimatable(d, p, v);
            break;
        }
    }
}

// ------------------------------------------------------------------ animatable properties
bool GetAnimatable(const ComputedStyle& s, Prop p, float v[4]) {
    auto c4 = [&](const Color& c) { v[0] = c.r; v[1] = c.g; v[2] = c.b; v[3] = c.a; return true; };
    auto l1 = [&](const Length& l) { if (l.unit != Unit::Px) return false; v[0] = l.v; return true; };
    switch (p) {
        case Prop::Opacity: v[0] = s.opacity; return true;
        case Prop::BackgroundColor: return c4(s.background);
        case Prop::Color: return c4(s.color);
        case Prop::BackgroundImageTint: return c4(s.imageTint);
        case Prop::BorderLeftColor: case Prop::BorderTopColor: case Prop::BorderRightColor: case Prop::BorderBottomColor:
            return c4(s.borderColor[(int)p - (int)Prop::BorderLeftColor]);
        case Prop::BorderLeftWidth: case Prop::BorderTopWidth: case Prop::BorderRightWidth: case Prop::BorderBottomWidth:
            v[0] = s.borderWidth[(int)p - (int)Prop::BorderLeftWidth]; return true;
        case Prop::BorderTopLeftRadius: case Prop::BorderTopRightRadius: case Prop::BorderBottomRightRadius: case Prop::BorderBottomLeftRadius:
            return l1(s.radius[(int)p - (int)Prop::BorderTopLeftRadius]);
        case Prop::Width: return l1(s.width);
        case Prop::Height: return l1(s.height);
        case Prop::Left: return l1(s.left);
        case Prop::Top: return l1(s.top);
        case Prop::Right: return l1(s.right);
        case Prop::Bottom: return l1(s.bottom);
        case Prop::MarginLeft: case Prop::MarginTop: case Prop::MarginRight: case Prop::MarginBottom:
            return l1(s.margin[(int)p - (int)Prop::MarginLeft]);
        case Prop::PaddingLeft: case Prop::PaddingTop: case Prop::PaddingRight: case Prop::PaddingBottom:
            return l1(s.padding[(int)p - (int)Prop::PaddingLeft]);
        case Prop::FontSize: v[0] = s.fontSize; return true;
        case Prop::Rotate: v[0] = s.rotate; return true;
        case Prop::Scale: v[0] = s.scale.x; v[1] = s.scale.y; return true;
        case Prop::Translate:
            if (s.translate[0].unit == Unit::Percent || s.translate[1].unit == Unit::Percent) return false;
            v[0] = s.translate[0].v; v[1] = s.translate[1].v; return true;
        case Prop::FlexGrow: v[0] = s.flexGrow; return true;
        default: return false;
    }
}

void SetAnimatable(ComputedStyle& s, Prop p, const float v[4]) {
    auto c4 = [&](Color& c) { c = {v[0], v[1], v[2], v[3]}; };
    switch (p) {
        case Prop::Opacity: s.opacity = v[0]; break;
        case Prop::BackgroundColor: c4(s.background); break;
        case Prop::Color: c4(s.color); break;
        case Prop::BackgroundImageTint: c4(s.imageTint); break;
        case Prop::BorderLeftColor: case Prop::BorderTopColor: case Prop::BorderRightColor: case Prop::BorderBottomColor:
            c4(s.borderColor[(int)p - (int)Prop::BorderLeftColor]); break;
        case Prop::BorderLeftWidth: case Prop::BorderTopWidth: case Prop::BorderRightWidth: case Prop::BorderBottomWidth:
            s.borderWidth[(int)p - (int)Prop::BorderLeftWidth] = v[0]; break;
        case Prop::BorderTopLeftRadius: case Prop::BorderTopRightRadius: case Prop::BorderBottomRightRadius: case Prop::BorderBottomLeftRadius:
            s.radius[(int)p - (int)Prop::BorderTopLeftRadius] = Length::Px(v[0]); break;
        case Prop::Width: s.width = Length::Px(v[0]); break;
        case Prop::Height: s.height = Length::Px(v[0]); break;
        case Prop::Left: s.left = Length::Px(v[0]); break;
        case Prop::Top: s.top = Length::Px(v[0]); break;
        case Prop::Right: s.right = Length::Px(v[0]); break;
        case Prop::Bottom: s.bottom = Length::Px(v[0]); break;
        case Prop::MarginLeft: case Prop::MarginTop: case Prop::MarginRight: case Prop::MarginBottom:
            s.margin[(int)p - (int)Prop::MarginLeft] = Length::Px(v[0]); break;
        case Prop::PaddingLeft: case Prop::PaddingTop: case Prop::PaddingRight: case Prop::PaddingBottom:
            s.padding[(int)p - (int)Prop::PaddingLeft] = Length::Px(v[0]); break;
        case Prop::FontSize: s.fontSize = v[0]; break;
        case Prop::Rotate: s.rotate = v[0]; break;
        case Prop::Scale: s.scale = {v[0], v[1]}; break;
        case Prop::Translate: s.translate[0] = Length::Px(v[0]); s.translate[1] = Length::Px(v[1]); break;
        case Prop::FlexGrow: s.flexGrow = v[0]; break;
        default: break;
    }
}

bool AffectsLayout(Prop p) {
    switch (p) {
        case Prop::Opacity: case Prop::BackgroundColor: case Prop::Color: case Prop::BackgroundImageTint:
        case Prop::BorderLeftColor: case Prop::BorderTopColor: case Prop::BorderRightColor: case Prop::BorderBottomColor:
        case Prop::BorderTopLeftRadius: case Prop::BorderTopRightRadius: case Prop::BorderBottomRightRadius: case Prop::BorderBottomLeftRadius:
        case Prop::Rotate: case Prop::Scale: case Prop::Translate:
            return false;
        default: return true;
    }
}

float EaseValue(Ease e, float t) {
    t = std::clamp(t, 0.0f, 1.0f);
    switch (e) {
        case Ease::Linear: return t;
        case Ease::EaseIn: return t * t * t;
        case Ease::EaseOut: { float u = 1 - t; return 1 - u * u * u; }
        case Ease::EaseInOut: return t < 0.5f ? 4 * t * t * t : 1 - std::pow(-2 * t + 2, 3.0f) / 2;
        default: return t * t * (3 - 2 * t);   // ease
    }
}

// ------------------------------------------------------------------ matching
namespace {
bool MatchSimple(const SimpleSelector& s, const VisualElement& e) {
    if (!s.type.empty() && s.type != e.TypeName()) return false;
    if (!s.id.empty() && s.id != e.name) return false;
    for (auto& c : s.classes) if (!e.HasClass(c)) return false;
    uint32_t ps = e.PseudoStates();
    if ((ps & s.pseudo) != s.pseudo) return false;
    if (ps & s.notPseudo) return false;
    return true;
}

bool MatchFrom(const ComplexSelector& sel, int part, const VisualElement* e) {
    if (!e || !MatchSimple(sel.parts[(size_t)part], *e)) return false;
    if (part == 0) return true;
    char comb = sel.combinators[(size_t)part - 1];
    if (comb == '>') return MatchFrom(sel, part - 1, e->Parent());
    for (const VisualElement* a = e->Parent(); a; a = a->Parent())
        if (MatchFrom(sel, part - 1, a)) return true;
    return false;
}
}  // namespace

bool SelectorMatches(const ComplexSelector& sel, const VisualElement& e) {
    return !sel.parts.empty() && MatchFrom(sel, (int)sel.parts.size() - 1, &e);
}

namespace {
std::string SimpleText(const SimpleSelector& s) {
    std::string t = s.any ? "*" : s.type;
    if (!s.id.empty()) t += "#" + s.id;
    for (auto& c : s.classes) t += "." + c;
    static const std::pair<uint32_t, const char*> kP[] = {{kHover, "hover"}, {kActive, "active"}, {kFocus, "focus"}, {kChecked, "checked"},
                                                         {kDisabled, "disabled"}, {kRoot, "root"}, {kSelected, "selected"}, {kInactive, "inactive"}};
    for (auto& [bit, n] : kP) {
        if (s.pseudo & bit) t += std::string(":") + n;
        if (s.notPseudo & bit) t += std::string(":not(:") + n + ")";
    }
    return t;
}
}  // namespace

std::vector<MatchedRule> MatchedRules(VisualElement& e) {
    std::vector<std::shared_ptr<StyleSheet>> sheets;
    if (Panel* p = e.GetPanel()) sheets = p->ThemeSheets();
    std::vector<VisualElement*> chain;
    for (VisualElement* a = &e; a; a = a->Parent()) chain.push_back(a);
    for (auto it = chain.rbegin(); it != chain.rend(); ++it)
        for (auto& s : (*it)->StyleSheets()) sheets.push_back(s);
    struct M { int spec, order; MatchedRule rule; };
    std::vector<M> found;
    int order = 0;
    std::function<void(const StyleSheet&)> visit = [&](const StyleSheet& sh) {
        for (auto& imp : sh.importedSheets) visit(*imp);
        for (const StyleRule& r : sh.rules) {
            for (const ComplexSelector& cs : r.selectors) {
                if (!SelectorMatches(cs, e)) continue;
                MatchedRule m;
                for (size_t i = 0; i < cs.parts.size(); ++i) {
                    if (i) m.selector += cs.combinators[i - 1] == '>' ? " > " : " ";
                    m.selector += SimpleText(cs.parts[i]);
                }
                m.sheet = sh.path;
                m.line = r.line;
                m.specificity = cs.specificity;
                for (auto& d : r.declarations) m.declarations.push_back(d.name + ": " + TokensText(d.value));
                found.push_back({cs.specificity, order, std::move(m)});
                break;
            }
            ++order;
        }
    };
    for (auto& s : sheets) visit(*s);
    std::stable_sort(found.begin(), found.end(), [](const M& a, const M& b) { return a.spec != b.spec ? a.spec < b.spec : a.order < b.order; });
    std::vector<MatchedRule> out;
    for (auto& m : found) out.push_back(std::move(m.rule));
    if (!e.InlineDeclarations().empty()) {
        MatchedRule in;
        in.selector = "inline style";
        for (auto& d : e.InlineDeclarations()) in.declarations.push_back(d.name + ": " + TokensText(d.value));
        out.push_back(std::move(in));
    }
    return out;
}

void ComputeStyle(VisualElement& e, const ComputedStyle* parent, const std::vector<std::shared_ptr<StyleSheet>>& sheets, ComputedStyle& out) {
    out = ComputedStyle{};
    if (parent) {
        out.color = parent->color;
        out.fontSize = parent->fontSize;
        out.font = parent->font;
        out.fontStyle = parent->fontStyle;
        out.textAlign = parent->textAlign;
        out.noWrap = parent->noWrap;
        out.letterSpacing = parent->letterSpacing;
        out.hidden = parent->hidden;
        out.variables = parent->variables;
    }
    struct Match { int spec; int order; const StyleRule* rule; const StyleSheet* sheet; };
    std::vector<Match> matches;
    int order = 0;
    std::function<void(const StyleSheet&)> addSheet = [&](const StyleSheet& sh) {
        for (auto& imp : sh.importedSheets) addSheet(*imp);
        for (const StyleRule& r : sh.rules) {
            int best = -1;
            for (const ComplexSelector& cs : r.selectors)
                if (cs.specificity > best && SelectorMatches(cs, e)) best = cs.specificity;
            if (best >= 0) matches.push_back({best, order, &r, &sh});
            ++order;
        }
    };
    for (auto& sh : sheets) addSheet(*sh);
    std::stable_sort(matches.begin(), matches.end(), [](const Match& a, const Match& b) {
        return a.spec != b.spec ? a.spec < b.spec : a.order < b.order;
    });
    // Variables first (they may be used by any declaration of this element).
    std::unordered_map<std::string, std::vector<Token>>* vars = nullptr;
    std::shared_ptr<std::unordered_map<std::string, std::vector<Token>>> ownVars;
    auto setVar = [&](const Declaration& d) {
        if (!ownVars) {
            ownVars = out.variables ? std::make_shared<std::unordered_map<std::string, std::vector<Token>>>(*out.variables)
                                    : std::make_shared<std::unordered_map<std::string, std::vector<Token>>>();
            vars = ownVars.get();
        }
        (*vars)[d.name] = d.value;
    };
    const auto& inlineDecls = InlineDeclarations(e);
    for (auto& m : matches)
        for (auto& d : m.rule->declarations) if (d.name.starts_with("--")) setVar(d);
    for (auto& d : inlineDecls) if (d.name.starts_with("--")) setVar(d);
    if (ownVars) out.variables = ownVars;
    const auto* varMap = out.variables.get();
    std::vector<Token> tmp;
    auto apply = [&](const Declaration& d, const std::string& base) {
        if (d.name.starts_with("--")) return;
        if (d.hasVar) {
            tmp.clear();
            SubstituteVars(d.value, varMap, tmp);
            ApplyProperty(out, d.name, d.prop, tmp, base, parent);
        } else {
            ApplyProperty(out, d.name, d.prop, d.value, base, parent);
        }
    };
    for (auto& m : matches)
        for (auto& d : m.rule->declarations) apply(d, m.sheet->path);
    for (auto& d : inlineDecls) apply(d, "");
}

}  // namespace prism::uitk
