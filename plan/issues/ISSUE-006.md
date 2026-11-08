---
{
  "id": "ISSUE-006",
  "title": "Web platform compatibility polyfills and experimental feature preferences",
  "status": "ready_to_build",
  "priority": "high",
  "dependencies": [],
  "decisions": [],
  "labels": ["engine", "compatibility"],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 3,
    "max_turns": 3,
    "projected_tokens": 15000,
    "recommended_topology": "worker"
  }
}
---

### Objective & Requirements
Enhance web compatibility for modern SPAs and complex web applications (e.g. GitHub code view, React/Vue/Angular apps, documentation portals):
- Configure Servo embedder preferences to enable experimental web platform features where available (`adoptedStyleSheets`, web components, `IntersectionObserver`).
- Provide early-injection polyfills before document scripts run to gracefully handle unsupported web APIs and prevent script crash loops.
- Avoid unhandled script termination that causes blank or incomplete component mounting (such as GitHub's `<react-app>` code view).

### Acceptance Criteria
- [ ] Audit and enable modern web platform feature flags in `src/engine/servo/host.rs` during Servo initialization.
- [ ] Implement early polyfill script injection for essential missing DOM/Blink APIs.
- [ ] Gracefully stub unsupported observer and style sheet APIs without throwing uncaught exceptions.
- [ ] Automated integration test loading modern component markup and verifying script execution does not abort.
