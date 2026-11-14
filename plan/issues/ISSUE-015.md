---
{
  "id": "ISSUE-015",
  "title": "Native HiDPI WebView scaling and dynamic per-monitor rescale adaptation",
  "status": "completed",
  "priority": "high",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "bug",
    "ui",
    "engine"
  ],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 5,
    "max_turns": 3,
    "projected_tokens": 15000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Requirements
Render Servo `WebView` framebuffers and built-in `about:` pages at the Wayland output's true physical HiDPI resolution instead of upscaling a `1.0x` logical buffer, and dynamically adapt when moving windows across monitors with different scale factors (e.g., laptop eDP-1 `1.5x` <-> external monitor `1.0x` or `2.0x`):
- Propagate the active window/monitor `scale_factor` (`f32`) from Iced (`iced::window::Event::Opened` via `iced::window::scale_factor`, plus `iced::window::Event::Rescaled(scale_factor)` on monitor transitions) through `NeowebApp` and `TabManager` into `WebEngine::set_scale_factor`.
- Keep viewport coordinates (`width`, `height`, pointer events, wheel deltas, and follow-mode hint overlays) in logical DIPs / CSS pixels while sizing Servo's `RenderingContext` and offscreen readback (`RenderFrame`) in physical device pixels (`round(logical * scale_factor)`).
- Configure `WebViewBuilder::hidpi_scale_factor` and `WebView::set_hidpi_scale_factor(euclid::Scale::new(scale_factor))` alongside `WebView::resize(PhysicalSize::new(phys_w, phys_h))` on initial creation, resize, rescale, new tab creation, and tab activation.
- Ensure built-in `about:` offscreen SVGs (`about:neoweb`, `about:help`, `about:blank`) also rasterize at `(phys_w, phys_h)` using the active `scale_factor`.
- Error handling & bounds safety: clamp finite `scale_factor` values to a safe operational range (`0.5..=8.0`, falling back to `1.0` for NaN/non-finite/non-positive inputs) and avoid redundant GPU texture reallocation when physical size and scale are unchanged.

### Acceptance Criteria
- [x] Automated unit and integration tests in `src/app.rs` verify that `NeowebApp` handles `Event::Window(iced::window::Event::Rescaled(scale))` (including monitor transitions `1.5 -> 1.0 -> 2.0` and ignoring invalid non-finite/non-positive values), updates all tabs via `TabManager`, and initializes newly opened tabs with the current `scale_factor`.
- [x] Automated unit and live Servo tests in `src/engine/servo/tests.rs` verify that `ServoEngine::set_scale_factor(scale)` keeps logical `viewport_size()` unchanged, updates `WebView::hidpi_scale_factor()` and physical framebuffer readback dimensions `(round(w * scale), round(h * scale))`, sets `window.devicePixelRatio` accurately while keeping `window.innerWidth` in logical CSS pixels, and adapts cleanly across live rescale transitions (`1.0 -> 1.5 -> 1.0`).
- [x] Automated unit test in `src/engine/servo/tests.rs` verifies built-in `about:` offscreen rendering (`about:neoweb`) rasterizes at physical dimensions `(round(w * scale), round(h * scale))` when `scale_factor != 1.0`.
- [x] Full `cargo clippy --all-targets -- -D warnings` (0 warnings) and `cargo test` (100% pass rate) pass after implementation.

### Architectural Discussion

> **Verification**: Criterion #1 (Automated unit and integration tests in `src/app.rs` verify that `NeowebApp` handles `Event::Window(iced::window::Event::Rescaled(scale))` (including monitor transitions `1.5 -> 1.0 -> 2.0` and ignoring invalid non-finite/non-positive values), updates all tabs via `TabManager`, and initializes newly opened tabs with the current `scale_factor`.) verified at 2026-11-14T16:53:32.430215173+00:00: Verified Rescaled transitions, invalid scale filtering, TabManager propagation, and new_tab scale inheritance

> **Verification**: Criterion #2 (Automated unit and live Servo tests in `src/engine/servo/tests.rs` verify that `ServoEngine::set_scale_factor(scale)` keeps logical `viewport_size()` unchanged, updates `WebView::hidpi_scale_factor()` and physical framebuffer readback dimensions `(round(w * scale), round(h * scale))`, sets `window.devicePixelRatio` accurately while keeping `window.innerWidth` in logical CSS pixels, and adapts cleanly across live rescale transitions (`1.0 -> 1.5 -> 1.0`).) verified at 2026-11-14T16:53:35.160979522+00:00: Verified live Servo hidpi_scale_factor, devicePixelRatio=1.5, logical innerWidth=1280, physical RenderFrame 1920x1050, and 1.5->1.0 rescale

> **Verification**: Criterion #3 (Automated unit test in `src/engine/servo/tests.rs` verifies built-in `about:` offscreen rendering (`about:neoweb`) rasterizes at physical dimensions `(round(w * scale), round(h * scale))` when `scale_factor != 1.0`.) verified at 2026-11-14T16:53:36.220477757+00:00: Verified about:neoweb offscreen SVG rasterizes at 1500x1050 for 1000x700@1.5x plus clamp/fallback behavior

> **Verification**: Criterion #4 (Full `cargo clippy --all-targets -- -D warnings` (0 warnings) and `cargo test` (100% pass rate) pass after implementation.) verified at 2026-11-14T16:53:36.950048803+00:00: 0 clippy warnings across all targets and 95/95 tests passing in cargo test

#### Completion — ✔ COMPLETED (2026-11-14T16:55:21.405760125+00:00)
- **Session ID**: [`ses_16a56368495b4aee876fa67fbbb3c62c`](sessions/ses_16a56368495b4aee876fa67fbbb3c62c/)
- **Track ID**: `tr_ses_16a5`
- **Shadow Commit**: `b281b3544484771556800b8baa43366a9f4a0c83` on `refs/heads/ants/checkpoints/v1`
- **Summary**: feat(ui,engine): support native HiDPI WebView scaling across monitors (#15)
