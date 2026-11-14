---
{
  "id": "ISSUE-004",
  "title": "Content blocking and Adblock rule engine via network request interception",
  "status": "ready_to_build",
  "priority": "medium",
  "milestone": null,
  "dependencies": [],
  "decisions": [],
  "target_projects": [],
  "summary": "",
  "labels": [
    "engine",
    "security"
  ],
  "estimation": {
    "size": "M",
    "points": 3,
    "blast_radius_files": 3,
    "max_turns": 3,
    "projected_tokens": 15000,
    "recommended_topology": "worker",
    "recommended_model": null,
    "risk_level": null
  }
}
---

### Objective & Requirements
Implement efficient content blocking and tracker prevention directly in Neoweb's navigation and resource loading pipelines:
- Intercept outgoing network requests and subresource loads before network dispatch.
- Match request URLs against EasyList / EasyPrivacy filter rules, host blocklists, or user-defined regex rules stored in `~/.config/neoweb/adblock.txt`.
- Block tracking domains, third-party analytics scripts, and intrusive advertising resources.
- Expose toggle command `:adblock <enable|disable|toggle>` and Lua bindings `luakit.adblock`.

### Acceptance Criteria
- [ ] Automated unit test in src/engine/servo/adblock.rs verifies Brave's adblock::Engine and FilterSet evaluate ABP/EasyList/uBlock Origin/hosts rules, third-party/domain options, resource type matching, and Engine::serialize/deserialize binary cache recovery on corrupt data
- [ ] Automated integration test in src/engine/servo/tests.rs verifies ServoTabDelegate::load_web_resource (mapping Destination to adblock request_type) and ServoTabDelegate::request_navigation intercept and block/redirect matching requests and url_cosmetic_resources returns element-hiding CSS selectors
- [ ] Automated unit test in src/engine/servo/adblock.rs verifies loading local blocklist rules from /neoweb/adblock.txt with graceful fallback when the file is missing or contains invalid lines
- [ ] Automated integration test in src/lua/mod.rs verifies Lua command :adblock <enable|disable|toggle|status> and luakit.adblock bindings toggle content blocking state and update the status bar indicator
- [ ] Automated end-to-end test in src/engine/servo/tests.rs verifies blocked domains return denied/cancelled status while legitimate first-party page assets load normally

### Architectural Discussion

#### Turn 1 — Architectural Refinement
- **Timestamp**: `2026-11-14T15:22:57.245285298+00:00`
- **Participants**: Human & AI Architect

> **Human**: Adopt Brave's adblock (adblock-rust) crate (MPL-2.0) instead of a custom URL matcher: use adblock::Engine and FilterSet to parse EasyList/EasyPrivacy, uBlock Origin, and hosts-format rules from ~/.config/neoweb/adblock.txt (with binary Engine::serialize/deserialize caching in ~/.cache/neoweb/adblock.dat); intercept subresources in ServoTabDelegate::load_web_resource with Destination-to-request-type mapping, referrer/source URL context for third-party matching, redirect surrogate responses via InterceptedWebResourceLoad::send_body_data, and hard cancellation via cancel(); deny blocked top-level/frame navigations in ServoTabDelegate::request_navigation; inject cosmetic element-hiding CSS selectors via url_cosmetic_resources; and expose :adblock <enable|disable|toggle|status|reload> and luakit.adblock with status bar indicator.
> **AI Architect**: Architectural analysis for 'Content blocking and Adblock rule engine via network request interception': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Updated criterion #1 (was: Implement fast URL prefix / substring / domain matcher for blocklist entries.; now: Integrate Brave's adblock (adblock-rust) Engine and FilterSet supporting ABP/EasyList/uBlock Origin/hosts filter syntax, third-party/domain options, resource type matching, and binary Engine::serialize/deserialize cache) at 2026-11-14T15:23:58.756278049+00:00: Adopt Brave adblock-rust engine

> **Scope Change**: Updated criterion #2 (was: Integrate request cancellation / denial in `ServoTabDelegate::request_navigation` and resource load hooks.; now: Intercept and block/redirect matching requests in ServoTabDelegate::load_web_resource (mapping Destination to adblock request_type) and ServoTabDelegate::request_navigation, and inject cosmetic element-hiding selectors via url_cosmetic_resources) at 2026-11-14T15:23:58.766540206+00:00: Use Servo 0.8.0 load_web_resource and cosmetic filtering

#### Turn 2 — Architectural Refinement
- **Timestamp**: `2026-11-14T15:24:37.694684296+00:00`
- **Participants**: Human & AI Architect

> **Human**: Error handling and recovery: if ~/.config/neoweb/adblock.txt is missing or unreadable, gracefully fall back to built-in baseline tracker rules without failing startup; if a filter rule is malformed, skip the invalid line and log a warning; if ~/.cache/neoweb/adblock.dat binary cache is missing, stale, or fails Engine::deserialize, automatically rebuild from text rules and overwrite the cache.
> **AI Architect**: Architectural analysis for 'Content blocking and Adblock rule engine via network request interception': requirements evaluated. Complexity tier assessed as M (5 story points).

> **Scope Change**: Updated criterion #1 (was: Integrate Brave's adblock (adblock-rust) Engine and FilterSet supporting ABP/EasyList/uBlock Origin/hosts filter syntax, third-party/domain options, resource type matching, and binary Engine::serialize/deserialize cache; now: Automated unit test in src/engine/servo/adblock.rs verifies Brave's adblock::Engine and FilterSet evaluate ABP/EasyList/uBlock Origin/hosts rules, third-party/domain options, resource type matching, and Engine::serialize/deserialize binary cache recovery on corrupt data) at 2026-11-14T15:24:37.699412354+00:00: Add explicit behavioral test contract

> **Scope Change**: Updated criterion #2 (was: Intercept and block/redirect matching requests in ServoTabDelegate::load_web_resource (mapping Destination to adblock request_type) and ServoTabDelegate::request_navigation, and inject cosmetic element-hiding selectors via url_cosmetic_resources; now: Automated integration test in src/engine/servo/tests.rs verifies ServoTabDelegate::load_web_resource (mapping Destination to adblock request_type) and ServoTabDelegate::request_navigation intercept and block/redirect matching requests and url_cosmetic_resources returns element-hiding CSS selectors) at 2026-11-14T15:24:37.703868859+00:00: Add explicit behavioral test contract

> **Scope Change**: Updated criterion #3 (was: Load local blocklist from `$XDG_CONFIG_HOME/neoweb/adblock.txt` if present.; now: Automated unit test in src/engine/servo/adblock.rs verifies loading local blocklist rules from /neoweb/adblock.txt with graceful fallback when the file is missing or contains invalid lines) at 2026-11-14T15:24:37.707831904+00:00: Add explicit behavioral test contract

> **Scope Change**: Updated criterion #4 (was: Expose Lua command `:adblock toggle` with status indicator in status bar.; now: Automated integration test in src/lua/mod.rs verifies Lua command :adblock <enable|disable|toggle|status> and luakit.adblock bindings toggle content blocking state and update the status bar indicator) at 2026-11-14T15:24:37.713000680+00:00: Add explicit behavioral test contract

> **Scope Change**: Updated criterion #5 (was: Automated unit test verifying blocked domains return denied/cancelled status without breaking legitimate page assets.; now: Automated end-to-end test in src/engine/servo/tests.rs verifies blocked domains return denied/cancelled status while legitimate first-party page assets load normally) at 2026-11-14T15:24:37.717272470+00:00: Add explicit test file location
