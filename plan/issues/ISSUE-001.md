---
{
  "id": "ISSUE-001",
  "title": "Favicon contrast adaptation for dark silhouettes on transparent backgrounds",
  "status": "completed",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "ui",
    "engine",
    "favicon",
    "contrast"
  ],
  "estimation": {
    "size": "S",
    "points": 2,
    "blast_radius_files": 2,
    "max_turns": 2,
    "projected_tokens": 10000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Requirements
When favicons declare transparent backgrounds with dark glyphs/silhouettes (e.g. GitHub's `#24292E` Octocat), they become nearly invisible against Neoweb's dark theme tab pills (`#1A1B26` / `#24283B`).
In `src/engine/icons.rs`, detect transparent favicons with low-luminance visible pixels (average luminance < 70 on non-transparent pixels) and invert/brighten them to high-contrast light colors (`#E6EDF3` / `#FFFFFF`) for dark tabs, while leaving colorful favicons untouched.

### Acceptance Criteria
- [x] Calculate opacity and average luminance of visible pixels in `src/engine/icons.rs::process_favicon_bytes`
- [x] Adapt near-black silhouettes on transparent backgrounds to light colors for dark UI
- [x] Preserve original alpha channel
- [x] Unit tests verifying that dark transparent SVGs/PNGs (like GitHub's favicon) are brightened while colorful favicons remain unaffected

### Architectural Discussion

> **Verification**: Criterion #1 (Calculate opacity and average luminance of visible pixels in `src/engine/icons.rs::process_favicon_bytes`) verified at 2026-11-14T12:38:10.165959116+00:00: adapt_dark_silhouette_contrast computes alpha>=20 opacity weights and Rec.709 luminance + chroma across normalize_favicon_rgba called by process_favicon_bytes

> **Verification**: Criterion #2 (Adapt near-black silhouettes on transparent backgrounds to light colors for dark UI) verified at 2026-11-14T12:38:10.864518006+00:00: Near-black silhouettes on transparent backgrounds (avg_luminance < 70.0 && avg_chroma < 45.0) invert RGB channels to light colors

> **Verification**: Criterion #3 (Preserve original alpha channel) verified at 2026-11-14T12:38:11.560194085+00:00: Original alpha channel (0, 128, 255) preserved identically while brightening RGB

> **Verification**: Criterion #4 (Unit tests verifying that dark transparent SVGs/PNGs (like GitHub's favicon) are brightened while colorful favicons remain unaffected) verified at 2026-11-14T12:38:12.258592876+00:00: 12/12 engine::icons tests and 92/92 full cargo test suite pass with 0 clippy warnings

#### Completion — ✔ COMPLETED (2026-11-14T12:42:01.898976242+00:00)
- **Session ID**: [`ses_eb5cbae5feb0492d81e1079d11e50e84`](sessions/ses_eb5cbae5feb0492d81e1079d11e50e84/)
- **Track ID**: `tr_ses_eb5c`
- **Shadow Commit**: `00fa0f88344cdc44c7032132caf734a7639e1393` on `refs/heads/ants/checkpoints/v1`
- **Summary**: feat(icons): adapt dark transparent favicons for dark UI contrast (#1)
