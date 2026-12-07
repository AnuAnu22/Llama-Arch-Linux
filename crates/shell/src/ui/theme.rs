//! Fluent-like dark-theme stylesheet for the GTK4 shell surfaces.

use gtk4::gdk::Display;
use gtk4::CssProvider;

/// The app palette in the default (dark) Fluent accent family.
const DARK: &str = "
@define-color llama-fg #FFFFFF;
@define-color llama-fg-secondary rgba(255, 255, 255, 0.77);
@define-color llama-fg-tertiary rgba(255, 255, 255, 0.53);
@define-color llama-divider rgba(255, 255, 255, 0.08);
@define-color llama-card rgba(255, 255, 255, 0.05);
@define-color llama-card-stroke rgba(255, 255, 255, 0.08);
@define-color llama-control rgba(255, 255, 255, 0.08);
@define-color llama-subtle rgba(255, 255, 255, 0.06);
@define-color llama-brand #FF8A3D;
@define-color llama-success #3FB950;
@define-color llama-amber #D29922;
@define-color llama-danger #F85149;
@define-color llama-muted #8B949E;
@define-color llama-link #4C8DFF;

window.llama-flyout {
  background-color: transparent;
  color: @llama-fg;
}

/* One continuous panel, like the macOS menu: no inner card chrome. The
   surface stays slightly translucent so it reads as a popover rather than a
   solid app window; GTK cannot sample the desktop behind it, so the alpha is
   kept high enough for text contrast on any wallpaper. */
.llama-surface {
  font-family: \"Adwaita Sans\", \"Inter\", \"Cantarell\", \"Noto Sans\", sans-serif;
  background-color: #1B1B1D;
  border: 1px solid rgba(255, 255, 255, 0.10);
  border-radius: 12px;
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
}

.llama-heading {
  font-size: 11px;
  font-weight: 700;
  color: @llama-fg-secondary;
}

.llama-body {
  font-size: 12px;
  color: @llama-fg-secondary;
}

.llama-caption {
  font-size: 11px;
  color: @llama-fg-tertiary;
}

/* The Windows soft-amber update strip above the models card. */
.llama-update-banner {
  background-color: rgba(210, 153, 34, 0.14);
  border: 1px solid rgba(210, 153, 34, 0.42);
  border-radius: 6px;
  padding: 6px 10px;
}

.llama-update-label {
  font-size: 12px;
  font-weight: 600;
  color: #E3B341;
}

.llama-preflight {
  color: @llama-amber;
}

.llama-update-link {
  font-size: 11px;
  color: @llama-link;
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 0 2px;
}

.llama-update-link:hover {
  text-decoration: underline;
}

.llama-chip {
  font-size: 10px;
  color: @llama-fg-secondary;
  background-color: rgba(255, 255, 255, 0.08);
  border-radius: 4px;
  padding: 2px 4px;
}

.llama-card {
  background-color: @llama-card;
  border: 1px solid @llama-card-stroke;
  border-radius: 8px;
}

.llama-section-title {
  font-size: 13px;
  font-weight: bold;
  color: @llama-fg-secondary;
}

.llama-divider {
  background-color: @llama-divider;
  min-height: 1px;
}

.llama-dot {
  min-width: 8px;
  min-height: 8px;
  border-radius: 9999px;
  background-color: @llama-muted;
}

.llama-dot-green {
  background-color: @llama-success;
}

.llama-dot-amber {
  background-color: @llama-amber;
}

.llama-dot-red {
  background-color: @llama-danger;
}

.llama-dot-gray {
  background-color: @llama-muted;
}

.llama-row {
  background: transparent;
  border-radius: 7px;
  padding: 6px 8px;
  transition: background-color 120ms ease;
}

.llama-row:hover {
  background-color: rgba(255, 255, 255, 0.055);
}

.llama-row:active {
  background-color: rgba(255, 255, 255, 0.085);
}

/* The row's navigation hit target: transparent chrome so the row itself
   paints the hover fill, exactly like the WinUI row body button. */
.llama-row-body {
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 0;
  min-height: 0;
  min-width: 0;
}

.llama-row-body:hover {
  background: transparent;
}

.llama-logo-tile {
  background-color: rgba(255, 255, 255, 0.055);
  border: 1px solid rgba(255, 255, 255, 0.045);
  border-radius: 7px;
}

.llama-logo-button {
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 3px;
  min-width: 0;
  min-height: 0;
  border-radius: 4px;
}

.llama-logo-button:hover {
  background-color: @llama-subtle;
}

.llama-installed-title {
  font-size: 13px;
  font-weight: 600;
  color: @llama-fg;
}

.llama-row-title {
  font-size: 13px;
  font-weight: 600;
  color: @llama-fg;
}

.llama-row-separator {
  font-size: 11px;
  color: @llama-fg-tertiary;
}

.llama-row-meta {
  font-size: 11px;
  color: @llama-fg-secondary;
}

.llama-row-description {
  font-size: 11px;
  color: @llama-fg-secondary;
}

.llama-hub-meta {
  font-size: 11px;
  color: @llama-fg-secondary;
}

.llama-chevron {
  color: @llama-fg-tertiary;
}

.llama-fit {
  font-size: 10px;
  font-weight: bold;
  padding: 1px 6px;
  border-radius: 8px;
}

.llama-fit-best {
  color: #05130a;
  background-color: #56D364;
}

.llama-fit-yes {
  color: #0d1b0d;
  background-color: @llama-success;
}

.llama-fit-maybe {
  color: #1d1500;
  background-color: @llama-amber;
}

.llama-fit-no {
  color: #ffffff;
  background-color: @llama-danger;
}

/* The download-destination hint under the hub search field. */
.llama-cache-hint {
  font-size: 11px;
  color: @llama-fg-tertiary;
}

/* Inline text-link buttons (the cache Change link, repo-page Back). */
.llama-link {
  font-size: 11px;
  color: @llama-link;
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 0 2px;
}

.llama-link:hover {
  text-decoration: underline;
}

/* The machine-memory line above the installed list. */
.llama-hardware {
  font-size: 11px;
  color: @llama-fg-tertiary;
}

.llama-device-indicator-gpu {
  color: @llama-link;
}

.llama-device-indicator-cpu {
  color: @llama-muted;
}

.llama-icon-button {
  background: transparent;
  border: none;
  padding: 5px;
  min-width: 28px;
  min-height: 28px;
  border-radius: 6px;
  color: @llama-fg-secondary;
  transition: background-color 120ms ease;
}

.llama-icon-button:hover {
  background-color: @llama-subtle;
}

.llama-icon-button:disabled {
  opacity: 0.4;
}

.llama-search {
  font-size: 13px;
  color: @llama-fg;
  background-color: rgba(255, 255, 255, 0.06);
  border: 1px solid rgba(255, 255, 255, 0.07);
  border-radius: 8px;
  padding: 5px 10px;
  min-height: 30px;
  transition: background-color 120ms ease, border-color 120ms ease;
}

.llama-search:focus-within {
  background-color: rgba(255, 255, 255, 0.085);
  border-color: rgba(76, 141, 255, 0.55);
}

.llama-search text {
  background: transparent;
  color: @llama-fg;
}

.llama-search placeholder {
  color: @llama-fg-tertiary;
}

.llama-fade {
  background: transparent;
}

.llama-detail-scroll {
  background: transparent;
}

.llama-fallback {
  color: @llama-fg;
  font-size: 14px;
}

window.llama-settings {
  background-color: #202020;
  color: @llama-fg;
}

.llama-settings-titlebar {
  padding: 8px 10px;
  background-color: #2B2B2B;
  border-bottom: 1px solid @llama-divider;
}

.llama-settings-title {
  font-size: 12px;
  font-weight: bold;
  color: @llama-fg-secondary;
}

.llama-settings-nav {
  background-color: transparent;
  padding: 10px 6px;
}

.llama-settings-nav row {
  border-radius: 6px;
  color: @llama-fg-secondary;
  font-size: 13px;
}

.llama-settings-nav row:hover {
  background-color: @llama-subtle;
}

.llama-settings-nav row:selected {
  background-color: rgba(255, 138, 61, 0.16);
  color: @llama-fg;
  box-shadow: inset 3px 0 0 @llama-brand;
}

.llama-settings-heading {
  font-size: 20px;
  font-weight: bold;
  color: @llama-fg;
}

.llama-card-title {
  font-size: 13px;
  font-weight: bold;
  color: @llama-fg;
}

.llama-card {
  padding: 14px 16px;
}

/* The flyout is one continuous surface; the Windows card chrome is dropped
   here so rows float on the panel like the macOS menu. Settings windows keep
   the roomier card below. */
.llama-card.llama-flyout-card {
  background: transparent;
  border: none;
  padding: 2px 6px 4px 6px;
}

.llama-footer {
  border-top: 1px solid rgba(255, 255, 255, 0.06);
  padding: 7px 0 0 0;
}

.llama-footer-version {
  font-size: 11px;
  font-weight: 600;
  color: @llama-fg-secondary;
}

.llama-footer-runtime {
  font-size: 11px;
  color: @llama-fg-tertiary;
}

.llama-footer .llama-icon-button {
  padding: 3px;
  min-width: 22px;
  min-height: 22px;
}

/* Slim, quiet scrollbars: the models list and Hub results reserve a
   gutter, so the thumb is styled to read as part of the card instead of
   the stock desktop scrollbar. */
scrollbar {
  background: transparent;
  border: none;
}

scrollbar.vertical {
  min-width: 10px;
}

scrollbar.vertical trough {
  background: transparent;
  border: none;
  margin: 0;
  min-width: 10px;
}

scrollbar.vertical slider {
  min-width: 6px;
  min-height: 32px;
  margin: 0;
  border: none;
  border-radius: 3px;
  background-color: rgba(255, 255, 255, 0.16);
}

scrollbar.horizontal slider {
  min-width: 32px;
  min-height: 6px;
  margin: 0;
  border: none;
  border-radius: 3px;
  background-color: rgba(255, 255, 255, 0.16);
}

scrollbar.vertical slider:hover {
  background-color: rgba(255, 255, 255, 0.28);
}

scrollbar.vertical slider:active {
  background-color: rgba(255, 255, 255, 0.36);
}

.llama-settings-footer {
  padding: 10px 16px;
  background-color: #2B2B2B;
  border-top: 1px solid @llama-divider;
}

.llama-error {
  color: @llama-danger;
}
";

/// Loads the Fluent-like stylesheet onto the display. Called once at app start.
pub fn apply(display: &Display) {
    let provider = CssProvider::new();
    provider.load_from_data(DARK);
    gtk4::style_context_add_provider_for_display(
        display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_USER,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stylesheet_is_not_empty() {
        assert!(DARK.trim().len() > 100);
        assert!(DARK.contains(".llama-card"));
        assert!(DARK.contains("#FF8A3D"));
    }
}
