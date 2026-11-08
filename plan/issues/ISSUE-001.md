---
{
  "id": "ISSUE-001",
  "title": "Favicon contrast adaptation for dark silhouettes on transparent backgrounds",
  "status": "ready_to_build",
  "priority": "medium",
  "dependencies": [],
  "decisions": [],
  "labels": ["ui", "engine", "favicon", "contrast"],
  "estimation": {
    "size": "S",
    "points": 2,
    "blast_radius_files": 2,
    "max_turns": 2,
    "projected_tokens": 10000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
When favicons declare transparent backgrounds with dark glyphs/silhouettes (e.g. GitHub's `#24292E` Octocat), they become nearly invisible against Neoweb's dark theme tab pills (`#1A1B26` / `#24283B`).
In `src/engine/icons.rs`, detect transparent favicons with low-luminance visible pixels (average luminance < 70 on non-transparent pixels) and invert/brighten them to high-contrast light colors (`#E6EDF3` / `#FFFFFF`) for dark tabs, while leaving colorful favicons untouched.

### Acceptance Criteria
- [ ] Calculate opacity and average luminance of visible pixels in `src/engine/icons.rs::process_favicon_bytes`
- [ ] Adapt near-black silhouettes on transparent backgrounds to light colors for dark UI
- [ ] Preserve original alpha channel
- [ ] Unit tests verifying that dark transparent SVGs/PNGs (like GitHub's favicon) are brightened while colorful favicons remain unaffected
