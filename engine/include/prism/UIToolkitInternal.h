// Prism Engine — UI Toolkit internals shared by the implementation files (not a public API).
#pragma once

#include "prism/UIToolkit.h"

namespace prism::uitk {

bool TokenToColor(const Token& t, Color& out);
bool TokenToLength(const Token& t, Length& out);
void ApplyProperty(ComputedStyle& s, const std::string& name, Prop prop, const std::vector<Token>& v, const std::string& base,
                   const ComputedStyle* parent);
void CopyProperty(ComputedStyle& dst, const ComputedStyle& src, Prop p);
bool GetAnimatable(const ComputedStyle& s, Prop p, float v[4]);
void SetAnimatable(ComputedStyle& s, Prop p, const float v[4]);
bool AffectsLayout(Prop p);
float EaseValue(Ease e, float t);
bool SelectorMatches(const ComplexSelector& sel, const VisualElement& e);
// Resolves the style of `e` from the sheets (in cascade order) and its inline declarations.
void ComputeStyle(VisualElement& e, const ComputedStyle* parent, const std::vector<std::shared_ptr<StyleSheet>>& sheets, ComputedStyle& out);
void NoteAncestorPseudo(uint32_t mask);   // pseudo states used left of a combinator
inline const std::vector<Declaration>& InlineDeclarations(const VisualElement& e) { return e.InlineDeclarations(); }

}  // namespace prism::uitk
