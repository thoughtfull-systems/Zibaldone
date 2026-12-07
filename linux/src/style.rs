//! Control spacing and checkbox styling for the desktop.

use std::cell::Cell;

use adw::prelude::*;
use gtk::{gdk, glib, pango};

use crate::checkbox::{self, CORNER_RADIUS, OUTLINE_OPACITY};

pub(crate) const DARK_ACCENT: &str = "#edaf6d";
pub(crate) const LIGHT_ACCENT: &str = "#2d3c58";

const WORKSPACE: &str = r#"
.zib-window {
    --zib-accent: #2d3c58;
    --zib-accent-ink: white;
    --zib-indicator: #2d3c58;
    --zib-paper: #fcfbf8;
    --zib-chrome: #f2f0eb;
    --zib-panel: #f7f5f0;
    --zib-ink: #282a2c;
    --zib-line: #dedbd3;
    --zib-field: #ffffff;
    --zib-muted: #606367;
    --zib-hover: #e8ebf0;
}
.zib-window.zib-dark {
    --zib-accent: #edaf6d;
    --zib-accent-ink: #30251d;
    --zib-indicator: #efa19a;
    --zib-paper: #353432;
    --zib-chrome: #3d3b38;
    --zib-panel: #393735;
    --zib-ink: #f2efea;
    --zib-line: #615c54;
    --zib-field: #41403c;
    --zib-muted: #cec7bb;
    --zib-hover: #46433d;
}
.zib-window:not(.zib-high-contrast) {
    background: var(--zib-paper);
    color: var(--zib-ink);
    --accent-color: var(--zib-accent);
    --accent-bg-color: var(--zib-accent);
    --accent-fg-color: var(--zib-accent-ink);
}
.zib-window:not(.zib-high-contrast) .zib-top-bar,
.zib-window:not(.zib-high-contrast) .zib-view-bar,
.zib-window:not(.zib-high-contrast) .zib-footer {
    background-color: var(--zib-chrome);
    color: var(--zib-ink);
}
.zib-window:not(.zib-high-contrast) .zib-sidebar {
    background-color: var(--zib-panel);
    color: var(--zib-ink);
}
.zib-window headerbar.zib-top-bar { min-height: 56px; }
.zib-top-bar > windowhandle > box { padding: 8px 14px; }
.zib-view-bar { padding: 0 14px; min-height: 41px; }
.zib-footer { padding: 4px 14px; min-height: 30px; }
.zib-top-bar button, .zib-view-bar button, .zib-footer button {
    font-size: 13px;
    font-weight: normal;
}
.zib-top-bar button label, .zib-view-bar button label, .zib-footer button label {
    font-weight: normal;
}
.zib-view-bar button.zib-mode-active label { font-weight: 650; }
.zib-top-bar button, .zib-footer button { padding: 4px 9px; }
.zib-top-bar button.flat, .zib-footer button.flat { background-image: none; }
.zib-window:not(.zib-high-contrast) .zib-search-button {
    background: var(--zib-field);
    border: 1px solid var(--zib-line);
}
.zib-window:not(.zib-high-contrast) .zib-search-button:hover {
    background: var(--zib-hover);
}
.zib-secondary { font-size: 11.5px; }
.zib-window:not(.zib-high-contrast) .zib-secondary { color: var(--zib-muted); }
.zib-window:not(.zib-high-contrast) .zib-search-pane {
    border-right: 1px solid var(--zib-line);
}
.zib-window:not(.zib-high-contrast) .zib-agent-pane {
    border-left: 1px solid var(--zib-line);
}
.zib-agent-pane headerbar { background: none; box-shadow: none; }
.zib-window .zib-agent-pane .top-bar { background-image: none; }
.zib-window:not(.zib-high-contrast) .zib-view-bar {
    border-bottom: 1px solid var(--zib-line);
}
.zib-window:not(.zib-high-contrast) .zib-footer {
    border-top: 1px solid var(--zib-line);
}
button.zib-mode {
    border-radius: 0;
    border-bottom: 2px solid transparent;
    padding: 6px 13px;
}
.zib-view-bar button.zib-mode-active { font-weight: bold; border-bottom-color: currentColor; }
.zib-window:not(.zib-high-contrast) button.zib-mode-active {
    border-bottom-color: var(--zib-indicator);
    color: var(--zib-accent);
}
.zib-window:not(.zib-high-contrast) button.suggested-action {
    background-color: var(--zib-accent);
    color: var(--zib-accent-ink);
}
.zib-window:not(.zib-high-contrast) button.suggested-action:disabled { opacity: 0.55; }
.zib-window.zib-dark:not(.zib-high-contrast) .zib-work-overdue {
    color: var(--zib-indicator);
}
.zib-note-column { padding: 16px 0 30px; }
.zib-note-tools { padding: 4px 0 4px 24px; }
.zib-breadcrumb { font-size: 14px; font-weight: 600; }
.zib-breadcrumb button { min-height: 24px; min-width: 0; padding: 2px 5px; }
.zib-window:not(.zib-high-contrast) .zib-breadcrumb { color: var(--zib-muted); }
.zib-note-editor {
    font-family: Charter, "Bitstream Charter", "DejaVu Serif", serif;
    font-size: 17px;
}
.zib-note-editor .zib-work-header { font-family: initial; font-size: initial; }
.zib-task-drawer { border-radius: 9px; margin: 5px 0 8px; }
.zib-task-drawer-editor { padding-bottom: 8px; }
.zib-drawer-context { padding: 8px 24px 0; }
.zib-drawer-actions button { min-height: 26px; min-width: 26px; padding: 0; }
.zib-window:not(.zib-high-contrast) .zib-task-drawer {
    background-color: var(--zib-field);
    box-shadow: inset 0 0 0 1px var(--zib-line);
}
.zib-work-filters { margin-right: 24px; }
.zib-work-sections { margin: 0 24px; }
.zib-work-start-body {
    min-height: 25px;
    padding-left: 0;
    padding-right: 8px;
    font-weight: 500;
}
.zib-window:not(.zib-high-contrast) .zib-work-start-body { color: var(--zib-muted); }
.zib-work-section-title { font-size: 15px; margin: 10px 0 3px; }
.zib-work-sections .zib-work-row { border-radius: 7px; padding: 3px 0; }
.zib-window:not(.zib-high-contrast) .zib-work-sections .zib-work-row {
    background: var(--zib-panel);
}
.zib-work-fields button,
.zib-work-fields menubutton > button { min-height: 26px; padding-top: 1px; padding-bottom: 1px; }
.zib-work-fields .zib-work-date > button {
    border-radius: 7px;
    padding-left: 8px;
    padding-right: 8px;
}
.zib-work-fields .zib-work-date label { font-size: 13px; }
.zib-window:not(.zib-high-contrast) .zib-work-fields .zib-work-date > button {
    background-color: var(--zib-field);
    box-shadow: inset 0 0 0 1px var(--zib-line);
}
.zib-window:not(.zib-high-contrast) .zib-work-fields .zib-work-date > button:hover {
    background-color: var(--zib-hover);
}
.zib-overview { padding: 24px 0; }
.zib-task-filters button { padding: 5px 10px; }
.zib-window:not(.zib-high-contrast) .zib-task-filters button:checked {
    background: var(--zib-hover);
    color: var(--zib-accent);
}
.zib-task-heading { border-radius: 8px; padding: 12px 16px; }
.zib-window:not(.zib-high-contrast) .zib-task-heading { background: var(--zib-hover); }
.zib-page-title {
    font-family: Charter, "Bitstream Charter", "DejaVu Serif", serif;
    font-size: 34px;
    font-weight: bold;
}
.zib-window:not(.zib-high-contrast) .zib-page-title { color: var(--zib-accent); }
.zib-task-list > row { padding: 4px 6px; }
.zib-backlinks { margin: 14px 8px 0; }
.zib-backlinks > title { padding: 8px 3px; font-weight: bold; }
.zib-window:not(.zib-high-contrast) .zib-backlinks {
    border-top: 1px solid var(--zib-line);
}
.zib-backlink-list { background: transparent; }
.zib-window:not(.zib-high-contrast) .zib-search-sidebar list > row {
    background: var(--zib-field);
    border: 1px solid var(--zib-line);
    border-radius: 6px;
    margin: 2px 0 4px;
}
.zib-window:not(.zib-high-contrast) .zib-search-sidebar list > row:hover,
.zib-window:not(.zib-high-contrast) .zib-search-sidebar list > row:selected {
    background: var(--zib-hover);
}
.zib-agent-heading { padding: 8px 10px; }
.zib-agent-tools { padding: 3px 10px; }
.zib-footer .zib-sync.success { color: inherit; }
.zib-backlink { margin: 2px 0 5px; border-radius: 6px; }
.zib-window:not(.zib-high-contrast) .zib-backlink {
    background: var(--zib-field);
    border: 1px solid var(--zib-line);
}
.zib-window:not(.zib-high-contrast) .zib-backlink:hover {
    background: var(--zib-hover);
}
.zib-window:not(.zib-high-contrast) .zib-backlink label.title {
    color: var(--zib-accent);
    font-weight: bold;
}
"#;

const COMPACT_CONTROLS: &str = "
button, entry:not(.flat), searchentry {
    min-height: 22px;
    padding: 3px 6px;
}
button.image-button,
menubutton.image-button > button,
splitbutton.image-button > button,
windowcontrols > button {
    min-width: 20px;
    padding: 3px 4px;
}
windowcontrols > button > image { padding: 2px 3px; }
headerbar > windowhandle > box { padding: 7px; }
headerbar.default-decoration > windowhandle > box { padding: 4px; }
headerbar:not(.default-decoration) { min-height: 42px; }
checkbutton, checkbutton.text-button { padding: 1px 2px; }
spinbutton { min-height: 28px; }
spinbutton:not(.vertical) > text { padding: 3px 5px; }
spinbutton:not(.vertical) > button {
    min-height: 16px;
    padding: 0 4px;
}
calendar > grid > label.day-number { padding: 2px 3px; }
dialog.alert .message-area { padding-top: 24px; }
dialog.alert.short .message-area { padding-top: 18px; }
dialog.alert .response-area > button { padding: 5px 8px; }
list > row:not(.expander), listview > row:not(.expander) { padding: 1px 2px; }
.navigation-sidebar > row {
    min-height: 28px;
    padding: 2px 5px;
}
row > box.header {
    margin-left: 8px;
    margin-right: 8px;
    min-height: 42px;
}
row > box.header > box.title {
    margin-bottom: 4px;
    margin-top: 4px;
}
popover:not(.menu) > contents { padding: 6px; }
popover.menu > contents > stack > box,
popover.menu > contents > scrolledwindow > viewport > stack > box { padding: 5px; }
popover.menu modelbutton,
popover.menu contents > list > row,
popover.menu contents > listview > row,
popover.menu scrolledwindow > viewport > list > row,
popover.menu scrolledwindow > viewport > listview > row {
    min-height: 22px;
    padding: 3px 8px;
}
";

pub(crate) fn install() {
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    let Some(display) = gdk::Display::default() else { return };
    if INSTALLED.replace(true) {
        return;
    }
    let provider = gtk::CssProvider::new();
    let icon = checkbox::check_icon();
    load(&provider, &icon);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let settings = gtk::Settings::for_display(&display);
    let font_provider = provider.clone();
    let font_icon = icon.clone();
    settings.connect_gtk_font_name_notify(move |_| load(&font_provider, &font_icon));
    settings.connect_gtk_xft_dpi_notify(move |_| load(&provider, &icon));
}

pub(crate) fn follow_desktop_theme(window: &adw::ApplicationWindow) {
    fn apply(style: &adw::StyleManager, window: &adw::ApplicationWindow) {
        for (class, enabled) in
            [("zib-dark", style.is_dark()), ("zib-high-contrast", style.is_high_contrast())]
        {
            if enabled {
                window.add_css_class(class);
            } else {
                window.remove_css_class(class);
            }
        }
    }
    let style = adw::StyleManager::default();
    apply(&style, window);
    style.connect_dark_notify(glib::clone!(
        #[weak]
        window,
        move |style| apply(style, &window)
    ));
    style.connect_high_contrast_notify(glib::clone!(
        #[weak]
        window,
        move |style| apply(style, &window)
    ));
}

fn load(provider: &gtk::CssProvider, icon: &str) {
    // Markdown draws its box over a bold monospace list prefix. Measure that font cell.
    let layout = gtk::Label::new(None).create_pango_layout(Some("- "));
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
    attributes.insert(pango::AttrString::new_family("monospace"));
    layout.set_attributes(Some(&attributes));
    let cell = layout.index_to_pos(0);
    #[allow(clippy::cast_precision_loss)]
    let (advance, height) =
        (cell.width() as f32 / pango::SCALE as f32, cell.height() as f32 / pango::SCALE as f32);
    let side = checkbox::side(height);
    // The text follows two cells, and the box is centered on the first one.
    let left = ((advance - side) / 2.0).round();
    let gap = (2.0 * advance - left - side).round().max(0.0);
    let column_padding = (gap - 2.0).max(3.0);
    let indicator_padding = (column_padding / 2.0).floor();
    let title_padding = column_padding - indicator_padding;
    let border = checkbox::border(side);
    let hover_opacity = OUTLINE_OPACITY + 0.05;
    let radius = side * CORNER_RADIUS;
    provider.load_from_string(&format!(
        r#"
{COMPACT_CONTROLS}
{WORKSPACE}
label.zib-archived-title,
.zib-archived label.title {{
    color: alpha(currentColor, 0.65);
    font-style: italic;
}}
.zib-sidebar {{
    background-color: var(--sidebar-bg-color);
    color: var(--sidebar-fg-color);
}}
.zib-search-sidebar {{ padding: 10px; }}
.zib-search-sidebar > scrolledwindow list.navigation-sidebar {{
    background-color: transparent;
    color: inherit;
}}
button.zib-task-expander {{ min-height: 20px; min-width: 16px; }}
button.zib-task-expander,
button.zib-work-title {{ padding: 2px {column_padding}px; }}
button.zib-work-title:dir(ltr) {{ padding-left: {title_padding}px; }}
button.zib-work-title:dir(rtl) {{ padding-right: {title_padding}px; }}
.zib-work-row-heading {{ border-radius: 9px; }}
entry.zib-work-addition:dir(ltr),
.zib-work-row-heading:dir(ltr) {{ padding-left: {column_padding}px; }}
entry.zib-work-addition:dir(rtl),
.zib-work-row-heading:dir(rtl) {{ padding-right: {column_padding}px; }}
.zib-work-row-heading:hover {{ background-color: alpha(currentColor, 0.07); }}
.zib-work-row-heading:active {{ background-color: alpha(currentColor, 0.16); }}
@media (prefers-contrast: more) {{
    .zib-work-row-heading:active,
    .zib-work-row-heading:hover {{ box-shadow: inset 0 0 0 1px alpha(currentColor, 0.5); }}
}}
.zib-work-row-heading button.zib-work-title {{
    background: transparent;
    box-shadow: none;
}}
.zib-work-row-indicator:dir(ltr) {{ padding: 2px {indicator_padding}px 2px 0; }}
.zib-work-row-indicator:dir(rtl) {{ padding: 2px 0 2px {indicator_padding}px; }}
image.zib-work-row-indicator {{ -gtk-icon-size: {side}px; }}
checkbutton {{ border-spacing: {gap}px; }}
.zib-work-column-content:dir(ltr) {{ margin-left: {column_padding}px; }}
.zib-work-column-content:dir(rtl) {{ margin-right: {column_padding}px; }}
.zib-work-row .zib-work-details:dir(ltr) {{ margin-left: {title_padding}px; }}
.zib-work-row .zib-work-details:dir(rtl) {{ margin-right: {title_padding}px; }}
checkbutton > check {{
    -gtk-icon-size: {side}px;
    border-radius: {radius}px;
    min-height: {side}px;
    min-width: {side}px;
    padding: 0;
}}
checkbutton > check:not(:checked):not(:indeterminate):not(:active) {{
    box-shadow: inset 0 0 0 {border}px rgb(from currentColor r g b / {OUTLINE_OPACITY});
}}
checkbutton > check:not(:checked):not(:indeterminate):not(:active):hover {{
    box-shadow: inset 0 0 0 {border}px rgb(from currentColor r g b / {hover_opacity});
}}
checkbutton > check:checked:not(:indeterminate) {{
    -gtk-icon-source: url("data:image/png;base64,{icon}");
}}
"#
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_controls_use_compact_heights() {
        crate::test_support::init_gtk();
        gtk::Settings::default().unwrap().set_gtk_font_name(Some("Adwaita Sans 11"));
        let controls: [gtk::Widget; 5] = [
            gtk::Button::with_label("Save").upcast(),
            gtk::Button::from_icon_name("view-more-symbolic").upcast(),
            gtk::Entry::new().upcast(),
            gtk::SearchEntry::new().upcast(),
            gtk::DropDown::from_strings(&["First", "Second"]).upcast(),
        ];
        for control in controls {
            let height = control.measure(gtk::Orientation::Vertical, -1).1;
            assert!((24..=30).contains(&height), "{} height: {height}", control.css_name());
        }
    }
}
