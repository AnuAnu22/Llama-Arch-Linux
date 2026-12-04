//! Fluent-like dark-theme stylesheet for the GTK4 shell surfaces.

use gtk4::CssProvider;
use gtk4::gdk::Display;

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

.llama-surface {
  background-color: #2D2D30;
  border: 1px solid @llama-card-stroke;
  border-radius: 8px;
}

.llama-heading {
  font-size: 13px;
  font-weight: bold;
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
  border-radius: 50%;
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
  border-radius: 4px;
  padding: 8px 6px;
}

.llama-row:hover {
  background-color: @llama-subtle;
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
  background-color: @llama-control;
  border-radius: 4px;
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
  font-size: 14px;
  font-weight: 600;
  color: @llama-fg;
}

.llama-row-title {
  font-size: 13px;
  font-weight: 600;
  color: @llama-fg;
}

.llama-row-separator {
  font-size: 12px;
  color: @llama-fg-tertiary;
}

.llama-row-meta {
  font-size: 12px;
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

.llama-device-indicator-gpu {
  color: @llama-link;
}

.llama-device-indicator-cpu {
  color: @llama-muted;
}

.llama-icon-button {
  background: transparent;
  border: none;
  padding: 6px;
  border-radius: 4px;
  color: @llama-fg-secondary;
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
  background-color: rgba(255, 255, 255, 0.08);
  border-radius: 4px;
  padding: 6px 8px;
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

/* The flyout's card keeps the Windows 8x10 inner inset; the settings
   windows use the roomier 16x14 above. */
.llama-card.llama-flyout-card {
  padding: 10px 8px;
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
}

scrollbar.vertical slider {
  min-width: 6px;
  min-height: 32px;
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
