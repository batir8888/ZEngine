//! Built-in themes (UITKTheme.cpp): one structural style sheet driven by colour variables, with a dark palette
//! for the editor and a light one for games.

use std::cell::RefCell;
use std::rc::Rc;

use super::style::StyleSheet;

const DARK_VARS: &str = r#"
.unity-panel {
    --text: #C4C4C4; --text-strong: #EEEEEE; --window: #383838; --border: #232323;
    --button: #585858; --button-hover: #676767; --button-pressed: #46607C;
    --input: #2A2A2A; --input-border: #212121; --input-hover: #656565; --focus: #3A79BB;
    --selection: #2C5D87; --row-hover: rgba(255, 255, 255, 0.063); --row-alt: rgba(255, 255, 255, 0.028);
    --menu: #313131; --menu-hover: #2C5D87; --scroller: rgba(0, 0, 0, 0.12); --thumb: #5F5F5F; --thumb-hover: #686868;
    --track: #5E5E5E; --dragger: #999999; --dragger-hover: #B4B4B4; --box: #3F3F3F; --header: #3C3C3C;
}
"#;

const LIGHT_VARS: &str = r#"
.unity-panel {
    --text: #101010; --text-strong: #000000; --window: #C8C8C8; --border: #999999;
    --button: #E4E4E4; --button-hover: #ECECEC; --button-pressed: #96C3FB;
    --input: #F0F0F0; --input-border: #B7B7B7; --input-hover: #8F8F8F; --focus: #3A72B0;
    --selection: #3A72B0; --row-hover: rgba(0, 0, 0, 0.06); --row-alt: rgba(0, 0, 0, 0.03);
    --menu: #F2F2F2; --menu-hover: #96C3FB; --scroller: rgba(0, 0, 0, 0.08); --thumb: #A0A0A0; --thumb-hover: #858585;
    --track: #9A9A9A; --dragger: #F5F5F5; --dragger-hover: #FFFFFF; --box: #D6D6D6; --header: #BDBDBD;
}
"#;

const COMMON: &str = r#"
.unity-panel { font-size: 12px; color: var(--text); }

.unity-label { padding: 2px 2px; }
.unity-text-element { white-space: normal; }

.unity-button {
    background-color: var(--button); border-width: 1px; border-color: var(--border); border-radius: 3px;
    padding: 1px 6px; margin: 1px 3px; min-height: 20px; -unity-text-align: middle-center; color: var(--text-strong);
    flex-shrink: 0; white-space: nowrap;
}
.unity-button:hover { background-color: var(--button-hover); }
.unity-button:active { background-color: var(--button-pressed); }
.unity-button:focus { border-color: var(--focus); }
.unity-button:disabled, .unity-base-field:disabled, .unity-label:disabled { opacity: 0.5; }

.unity-base-field { flex-direction: row; margin: 1px 3px; min-height: 20px; flex-shrink: 0; align-items: center; }
.unity-base-field__label {
    width: 120px; min-width: 40px; flex-shrink: 1; padding: 0 4px 0 2px; -unity-text-align: middle-left;
    white-space: nowrap; text-overflow: ellipsis; overflow: hidden;
}
.unity-base-field__label--draggable { cursor: resize-horizontal; }
.unity-base-field__input { flex-grow: 1; flex-shrink: 1; min-width: 20px; }

.unity-text-input {
    background-color: var(--input); border-width: 1px; border-color: var(--input-border); border-radius: 3px;
    padding: 1px 3px; min-height: 18px; cursor: text; -unity-text-align: middle-left; white-space: nowrap; overflow: hidden;
}
.unity-text-input:hover { border-color: var(--input-hover); }
.unity-text-input:focus { border-color: var(--focus); }
.unity-text-field--multiline .unity-text-input { min-height: 40px; -unity-text-align: upper-left; white-space: normal; }

.unity-toggle__input { flex-direction: row; align-items: center; flex-grow: 0; }
.unity-toggle--no-label .unity-toggle__input, .unity-foldout__toggle .unity-toggle__input { flex-grow: 1; }
.unity-toggle__checkmark {
    width: 14px; height: 14px; background-color: var(--input); border-width: 1px; border-color: var(--input-border);
    border-radius: 3px; color: var(--text); flex-shrink: 0;
}
.unity-toggle__checkmark:hover { border-color: var(--input-hover); }
.unity-toggle:focus .unity-toggle__checkmark { border-color: var(--focus); }
.unity-toggle__text { padding: 0 0 0 4px; }

.unity-foldout { flex-shrink: 0; }
.unity-foldout__toggle { margin: 1px 0; }
.unity-foldout__toggle .unity-toggle__checkmark { background-color: rgba(0, 0, 0, 0); border-width: 0; width: 12px; height: 12px; }
.unity-foldout__toggle .unity-toggle__text { -unity-font-style: bold; }
.unity-foldout__content { margin-left: 15px; }

.unity-base-slider__input { height: 18px; }
.unity-base-slider__tracker {
    position: absolute; left: 0; right: 0; top: 7px; height: 4px; background-color: var(--track); border-radius: 2px;
}
.unity-base-slider__fill { position: absolute; left: 0; top: 7px; height: 4px; background-color: var(--focus); border-radius: 2px; }
.unity-base-slider__dragger {
    position: absolute; left: 0; top: 3px; width: 12px; height: 12px; border-radius: 6px; background-color: var(--dragger);
    border-width: 1px; border-color: var(--input-border);
}
.unity-base-slider__dragger:hover { background-color: var(--dragger-hover); }
.unity-base-slider__text-field { width: 52px; flex-grow: 0; margin: 0 0 0 6px; }

.unity-progress-bar { margin: 1px 3px; flex-shrink: 0; }
.unity-progress-bar__background {
    height: 18px; background-color: var(--input); border-width: 1px; border-color: var(--input-border); border-radius: 3px;
}
.unity-progress-bar__progress { position: absolute; left: 0; top: 0; bottom: 0; background-color: var(--focus); border-radius: 2px; }
.unity-progress-bar__title-container { position: absolute; left: 0; top: 0; right: 0; bottom: 0; justify-content: center; }
.unity-progress-bar__title { -unity-text-align: middle-center; padding: 0; color: var(--text-strong); }

.unity-scroll-view__content-and-vertical-scroll-container { flex-direction: row; flex-grow: 1; flex-shrink: 1; }
.unity-scroll-view__content-viewport { flex-grow: 1; flex-shrink: 1; overflow: hidden; }
.unity-scroll-view__content-container { flex-shrink: 0; }
.unity-scroll-view__content-container--horizontal, .unity-scroll-view__content-container--vertical-horizontal { align-self: flex-start; min-width: 100%; }
.unity-scroller { background-color: var(--scroller); flex-shrink: 0; }
.unity-scroller--vertical { width: 10px; }
.unity-scroller--horizontal { height: 10px; }
.unity-scroller__dragger { position: absolute; background-color: var(--thumb); border-radius: 4px; }
.unity-scroller--vertical .unity-scroller__dragger { left: 2px; right: 2px; top: 0; }
.unity-scroller--horizontal .unity-scroller__dragger { top: 2px; bottom: 2px; left: 0; }
.unity-scroller__dragger:hover { background-color: var(--thumb-hover); }

.unity-list-view { min-height: 30px; }
.unity-list-view__scroll-view { flex-grow: 1; }
.unity-collection-view__item { padding-left: 4px; justify-content: center; }
.unity-collection-view__item:hover { background-color: var(--row-hover); }
.unity-collection-view__item--alternative-background { background-color: var(--row-alt); }
.unity-collection-view__item--selected { background-color: var(--selection); }
.unity-collection-view__item--selected:hover { background-color: var(--selection); }

.unity-tree-view { flex-grow: 1; }
.unity-tree-view__list { flex-grow: 1; }
.unity-tree-view__item { flex-direction: row; align-items: center; }
.unity-tree-view__item-toggle { width: 14px; height: 14px; flex-shrink: 0; color: var(--text); opacity: 0.75; }
.unity-tree-view__item-content { flex-grow: 1; flex-shrink: 1; flex-direction: row; align-items: center; }

.unity-base-popup-field__input {
    flex-direction: row; align-items: center; background-color: var(--button); border-width: 1px; border-color: var(--border);
    border-radius: 3px; padding: 0 4px; min-height: 18px;
}
.unity-base-popup-field__input:hover { background-color: var(--button-hover); }
.unity-base-popup-field:focus .unity-base-popup-field__input { border-color: var(--focus); }
.unity-base-popup-field__text { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.unity-base-popup-field__arrow { width: 12px; height: 12px; color: var(--text); flex-shrink: 0; }

.unity-base-dropdown {
    background-color: var(--menu); border-width: 1px; border-color: var(--border); border-radius: 3px; padding: 3px 0;
}
.unity-base-dropdown__item { flex-direction: row; align-items: center; height: 20px; padding-right: 12px; }
.unity-base-dropdown__item:hover, .unity-base-dropdown__item--hot { background-color: var(--menu-hover); }
.unity-base-dropdown__item:disabled { background-color: rgba(0, 0, 0, 0); }
.unity-base-dropdown__checkmark { width: 16px; height: 16px; margin: 0 2px; }
.unity-base-dropdown__label { padding: 0; white-space: nowrap; flex-grow: 1; }
.unity-base-dropdown__shortcut { padding: 0 0 0 24px; white-space: nowrap; color: #9A9AA4; -unity-text-align: middle-right; }
.unity-base-dropdown__arrow { width: 12px; height: 12px; margin-left: 6px; color: var(--text); flex-shrink: 0; }
.unity-base-dropdown__separator { height: 1px; margin: 3px 0; background-color: var(--border); }
.unity-panel .unity-base-dropdown.unity-color-picker { padding: 10px; }
.unity-color-picker__hue { height: 14px; margin: 10px 0 7px; }
.unity-color-picker .unity-base-field { margin: 1px 0; }
.unity-color-picker .unity-base-field__label { width: 18px; min-width: 18px; padding: 0; }
.unity-color-picker .unity-base-slider__tracker { left: 5px; right: 5px; top: 4px; height: 10px; }
.unity-color-picker .unity-base-slider__fill { display: none; }
.unity-color-picker .unity-base-slider__dragger {
    width: 10px; height: 16px; top: 1px; border-radius: 3px; background-color: white;
}
.unity-color-picker .unity-base-slider__text-field { margin: 0 0 0 8px; width: 58px; }
.unity-color-picker__footer { flex-direction: row; align-items: center; margin-top: 7px; }
.unity-color-picker__original, .unity-color-picker__current { flex-grow: 1; flex-basis: 0; height: 22px; }
.unity-color-picker__original.unity-button { margin: 0 2px 0 0; padding: 0; border-width: 0; cursor: link; }
.unity-color-picker .unity-slider:focus .unity-base-slider__dragger { border-color: var(--focus); border-width: 2px; }
.unity-color-picker__hex.unity-text-field { width: 126px; margin-left: 12px; }
.unity-color-picker__hex .unity-base-field__label { width: 30px; min-width: 30px; }
.unity-color-picker__hex .unity-text-input { min-height: 22px; }

.unity-radio-button-group__container { flex-direction: row; flex-wrap: wrap; }
.unity-radio-button { flex-direction: row; align-items: center; margin-right: 10px; }
.unity-radio-button__checkmark-background {
    width: 14px; height: 14px; border-radius: 7px; background-color: var(--input); border-width: 1px;
    border-color: var(--input-border); color: var(--text);
}
.unity-radio-button__label { padding: 0 0 0 4px; }

.unity-composite-field__input { flex-direction: row; }
.unity-composite-field__field { flex-grow: 1; flex-basis: 0; margin: 0 0 0 4px; min-width: 0; }
.unity-composite-field__field--first { margin-left: 0; }
.unity-composite-field__input > .unity-composite-field__field > .unity-base-field__label { width: auto; min-width: 12px; padding: 0 3px 0 0; flex-shrink: 0; }

.unity-color-field__input {
    background-color: var(--input); border-width: 1px; border-color: var(--input-border); border-radius: 3px; padding: 2px;
}
.unity-color-field__color { flex-grow: 1; height: 14px; }
.unity-color-field__input:hover { border-color: var(--input-hover); }
.unity-color-field:focus .unity-color-field__input { border-color: var(--focus); }

.unity-help-box {
    flex-direction: row; align-items: center; background-color: var(--box); border-width: 1px; border-color: var(--border);
    border-radius: 3px; padding: 4px; margin: 2px 3px; flex-shrink: 0;
}
.unity-help-box__icon { width: 14px; height: 14px; margin-right: 6px; flex-shrink: 0; }
.unity-help-box__label { flex-shrink: 1; padding: 0; }

.unity-box { background-color: var(--box); border-width: 1px; border-color: var(--border); }
.unity-group-box { margin: 3px; padding: 3px; }
.unity-group-box__label { -unity-font-style: bold; }

.unity-tab-view { flex-grow: 1; }
.unity-tab-view__header-container { flex-direction: row; border-bottom-width: 1px; border-color: var(--border); flex-shrink: 0; }
.unity-tab__header {
    padding: 3px 10px; background-color: var(--header); border-width: 1px; border-bottom-width: 0; border-color: var(--border);
    border-top-left-radius: 3px; border-top-right-radius: 3px; margin-right: 2px;
}
.unity-tab__header:hover { background-color: var(--button-hover); }
.unity-tab__header--selected { background-color: var(--window); color: var(--text-strong); }
.unity-tab-view__content-container { flex-grow: 1; }
"#;

/// (dark, light), parsed on first use.
type Themes = (Option<Rc<StyleSheet>>, Option<Rc<StyleSheet>>);

thread_local! {
    static THEMES: RefCell<Themes> = const { RefCell::new((None, None)) };
}

/// Built-in theme by name: "dark" for the editor, "runtime" (or "light") for games.
pub fn default_theme(name: &str) -> Rc<StyleSheet> {
    THEMES.with(|t| {
        let mut t = t.borrow_mut();
        if name == "runtime" || name == "light" {
            t.1.get_or_insert_with(|| StyleSheet::parse(&format!("{LIGHT_VARS}{COMMON}"), "builtin:theme/runtime.uss"))
                .clone()
        } else {
            t.0.get_or_insert_with(|| StyleSheet::parse(&format!("{DARK_VARS}{COMMON}"), "builtin:theme/dark.uss"))
                .clone()
        }
    })
}
