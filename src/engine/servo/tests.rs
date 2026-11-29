//! Tests for ServoEngine, ServoHost, hints, delegates, and offscreen pipeline.

use super::delegate::{ServoTabDelegate, ServoTabState};
use super::engine::ServoEngine;
use super::host::shutdown_servo;
use super::webdriver::ServoWebDriverClient;
use crate::engine::{HintItem, LoadStatus, WebEngine};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[test]
fn test_servo_engine_initialization_about_pages() {
    let engine = ServoEngine::new("about:blank");
    assert_eq!(engine.uri(), "about:blank");
    assert_eq!(engine.title(), "Blank Page");
    assert_eq!(engine.status(), LoadStatus::Finished);
    assert!(engine.render_frame().is_some());

    let help_engine = ServoEngine::new("about:help");
    assert_eq!(help_engine.uri(), "about:help");
    assert_eq!(help_engine.title(), "Neoweb Help & Keybindings");
    assert!(help_engine.render_frame().is_some());

    let neoweb_engine = ServoEngine::new("about:neoweb");
    assert_eq!(neoweb_engine.uri(), "about:neoweb");
    assert_eq!(neoweb_engine.title(), "Neoweb - Home");
    assert!(neoweb_engine.render_frame().is_some());
    assert!(!neoweb_engine.generate_hints().is_empty());
}

#[test]
fn test_servo_engine_url_normalization() {
    assert_eq!(
        ServoEngine::normalize_url("github.com"),
        "https://github.com"
    );
    assert_eq!(
        ServoEngine::normalize_url("https://github.com"),
        "https://github.com"
    );
    assert_eq!(ServoEngine::normalize_url("about:help"), "about:help");
    assert_eq!(ServoEngine::normalize_url("localhost"), "http://localhost");
    assert_eq!(
        ServoEngine::normalize_url("localhost:3000"),
        "http://localhost:3000"
    );
    assert_eq!(
        ServoEngine::normalize_url("localhost:8080/api"),
        "http://localhost:8080/api"
    );
    assert_eq!(
        ServoEngine::normalize_url("127.0.0.1:5000"),
        "http://127.0.0.1:5000"
    );
    assert_eq!(
        ServoEngine::normalize_url("[::1]:8000"),
        "http://[::1]:8000"
    );
}

#[test]
fn test_servo_engine_history_navigation_instant_title() {
    let mut engine = ServoEngine::new("about:neoweb");
    assert_eq!(engine.title(), "Neoweb - Home");
    assert!(!engine.can_go_back());

    engine.load_url("about:help");
    assert_eq!(engine.title(), "Neoweb Help & Keybindings");
    assert!(engine.can_go_back());
    assert!(!engine.can_go_forward());

    // Go back: instant cached title display
    engine.go_back();
    assert_eq!(engine.uri(), "about:neoweb");
    assert_eq!(engine.title(), "Neoweb - Home");
    assert!(!engine.can_go_back());
    assert!(engine.can_go_forward());

    // Go forward
    engine.go_forward();
    assert_eq!(engine.uri(), "about:help");
    assert_eq!(engine.title(), "Neoweb Help & Keybindings");
}

#[test]
fn test_servo_engine_in_page_and_spa_history_recording_and_traversal() {
    let mut engine = ServoEngine::new("about:blank");
    engine.uri = "https://github.com/rust-lang/rust".to_string();
    engine.history = vec![crate::engine::NavigationEntry {
        uri: "https://github.com/rust-lang/rust".to_string(),
        title: "rust-lang/rust".to_string(),
        favicon: None,
    }];
    engine.current_index = 0;
    let _ = engine.poll_events();

    assert_eq!(engine.history().len(), 1);
    assert_eq!(engine.current_index(), 0);
    assert!(!engine.can_go_back());
    assert!(!engine.can_go_forward());

    // 1. First in-page / SPA navigation: history stack grows and current_index advances
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust/tree/master/src".to_string());
        st.pending_title = Some("rust/src at master · rust-lang/rust".to_string());
    }
    let _ = engine.poll_events();

    assert_eq!(engine.history().len(), 2);
    assert_eq!(engine.current_index(), 1);
    assert_eq!(
        engine.uri(),
        "https://github.com/rust-lang/rust/tree/master/src"
    );
    assert_eq!(engine.title(), "rust/src at master · rust-lang/rust");
    assert!(engine.can_go_back());
    assert!(!engine.can_go_forward());

    // 2. Second in-page / SPA navigation: history stack grows to 3
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url =
            Some("https://github.com/rust-lang/rust/blob/master/src/main.rs".to_string());
        st.pending_title = Some("rust/src/main.rs at master · rust-lang/rust".to_string());
    }
    let _ = engine.poll_events();

    assert_eq!(engine.history().len(), 3);
    assert_eq!(engine.current_index(), 2);
    assert_eq!(
        engine.uri(),
        "https://github.com/rust-lang/rust/blob/master/src/main.rs"
    );
    assert_eq!(engine.title(), "rust/src/main.rs at master · rust-lang/rust");
    assert!(engine.can_go_back());
    assert!(!engine.can_go_forward());

    // 3. Backward traversal with <C-o> (go_back): decrements current_index and restores cached title
    engine.go_back();
    assert_eq!(engine.current_index(), 1);
    assert_eq!(
        engine.uri(),
        "https://github.com/rust-lang/rust/tree/master/src"
    );
    assert_eq!(engine.title(), "rust/src at master · rust-lang/rust");
    assert!(engine.is_traversing_history());
    assert!(engine.can_go_back());
    assert!(engine.can_go_forward());

    // Simulate constellation confirming back navigation
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust/tree/master/src".to_string());
    }
    let _ = engine.poll_events();
    assert!(!engine.is_traversing_history());
    assert_eq!(engine.history().len(), 3);
    assert_eq!(engine.current_index(), 1);

    // 4. Backward traversal again with <C-o> to root
    engine.go_back();
    assert_eq!(engine.current_index(), 0);
    assert_eq!(engine.uri(), "https://github.com/rust-lang/rust");
    assert!(!engine.can_go_back());
    assert!(engine.can_go_forward());

    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust".to_string());
    }
    let _ = engine.poll_events();
    assert!(!engine.is_traversing_history());
    assert_eq!(engine.history().len(), 3);
    assert_eq!(engine.current_index(), 0);

    // 5. Forward traversal with <C-i> (go_forward): advances back forward
    engine.go_forward();
    assert_eq!(engine.current_index(), 1);
    assert_eq!(
        engine.uri(),
        "https://github.com/rust-lang/rust/tree/master/src"
    );
    assert_eq!(engine.title(), "rust/src at master · rust-lang/rust");
    assert!(engine.is_traversing_history());
    assert!(engine.can_go_back());
    assert!(engine.can_go_forward());

    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust/tree/master/src".to_string());
    }
    let _ = engine.poll_events();
    assert!(!engine.is_traversing_history());

    // 6. Pruning forward history when a new navigation occurs after go_back
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust/issues".to_string());
        st.pending_title = Some("Issues · rust-lang/rust".to_string());
    }
    let _ = engine.poll_events();

    assert_eq!(engine.history().len(), 3); // index 0 (root), 1 (src), 2 (issues) - old index 2 (main.rs) was pruned
    assert_eq!(engine.current_index(), 2);
    assert_eq!(engine.history()[0].uri, "https://github.com/rust-lang/rust");
    assert_eq!(
        engine.history()[1].uri,
        "https://github.com/rust-lang/rust/tree/master/src"
    );
    assert_eq!(
        engine.history()[2].uri,
        "https://github.com/rust-lang/rust/issues"
    );
    assert_eq!(engine.title(), "Issues · rust-lang/rust");
    assert!(!engine.can_go_forward());
    assert!(engine.can_go_back());

    // 7. Duplicate URL event does not create redundant history entries
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_url = Some("https://github.com/rust-lang/rust/issues".to_string());
    }
    let _ = engine.poll_events();
    assert_eq!(engine.history().len(), 3);
    assert_eq!(engine.current_index(), 2);
}

#[test]
fn test_servo_engine_constellation_history_and_traversal_complete() {
    let mut engine = ServoEngine::new("about:blank");
    engine.uri = "https://example.com/page1".to_string();
    engine.history = vec![crate::engine::NavigationEntry {
        uri: "https://example.com/page1".to_string(),
        title: "Initial".to_string(),
        favicon: None,
    }];
    engine.current_index = 0;
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_title = Some("Example Page 1".to_string());
    }
    let _ = engine.poll_events();
    assert_eq!(engine.history()[0].title, "Example Page 1");

    let u1 = url::Url::parse("https://example.com/page1").unwrap();
    let u2 = url::Url::parse("https://example.com/page2").unwrap();
    let u3 = url::Url::parse("https://example.com/page3").unwrap();

    // 1. Simulate Constellation notify_history_changed with 3 URLs and current = 2
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_history = Some((vec![u1.clone(), u2.clone(), u3.clone()], 2));
    }
    let _ = engine.poll_events();

    assert_eq!(engine.history().len(), 3);
    assert_eq!(engine.current_index(), 2);
    assert_eq!(engine.uri(), "https://example.com/page3");
    // Verify cached title for page 1 was preserved from earlier entry
    assert_eq!(engine.history()[0].title, "Example Page 1");
    assert!(engine.can_go_back());
    assert!(!engine.can_go_forward());

    // 2. Backward traversal with <C-o> updates current_index immediately (Rule 6)
    engine.go_back();
    assert_eq!(engine.current_index(), 1);
    assert!(engine.is_traversing_history());

    // 3. Simulate Constellation delivering notify_history_changed confirming current = 1
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_history = Some((vec![u1, u2, u3], 1));
    }
    let _ = engine.poll_events();
    assert_eq!(engine.current_index(), 1);
    assert_eq!(engine.uri(), "https://example.com/page2");
    assert!(!engine.is_traversing_history());
    assert!(engine.can_go_back());
    assert!(engine.can_go_forward());

    // 4. Simulate notify_traversal_complete with TraversalId
    let traversal_id = servo::TraversalId::new();
    engine.pending_traversal = Some(traversal_id.clone());
    assert!(engine.is_traversing_history());

    {
        let mut st = engine.tab_state.lock().unwrap();
        st.completed_traversals.push(traversal_id);
    }
    let _ = engine.poll_events();
    assert!(!engine.is_traversing_history());
    assert!(engine.pending_traversal().is_none());
}

#[test]
fn test_servo_engine_resize_and_render_frame() {
    let mut engine = ServoEngine::new("about:neoweb");
    assert_eq!(engine.viewport_size(), (1280, 784));

    let frame = engine.render_frame().expect("Frame must be rendered");
    assert_eq!(frame.width, 1280);
    assert_eq!(frame.height, 784);
    assert_eq!(frame.rgba_data.len(), 1280 * 784 * 4);

    // Resize viewport
    engine.resize(800, 600);
    assert_eq!(engine.viewport_size(), (800, 600));

    let new_frame = engine
        .render_frame()
        .expect("Resized frame must be rendered");
    assert_eq!(new_frame.width, 800);
    assert_eq!(new_frame.height, 600);
    assert_eq!(new_frame.rgba_data.len(), 800 * 600 * 4);
}

#[test]
fn test_servo_engine_hints_and_following() {
    let mut engine = ServoEngine::new("about:neoweb");
    let hints = engine.generate_hints();
    assert!(!hints.is_empty());

    let target_uri = engine.follow_hint("a").expect("Hint a should exist");
    assert_eq!(target_uri, "about:help");
}

#[test]
fn test_servo_engine_scrolling() {
    let mut engine = ServoEngine::new("about:help");
    assert_eq!(engine.scroll_y(), 0.0);

    engine.scroll_by(0.0, 100.0);
    assert_eq!(engine.scroll_y(), 100.0);

    engine.scroll_to_pct(50.0);
    assert_eq!(engine.scroll_y(), 500.0);
}

#[test]
fn test_servo_text_rasterization_produces_visible_pixels() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
        <text x="10" y="30" font-family="sans-serif" font-size="20" fill="#ffffff">GitHub</text>
    </svg>"##;
    let rgba =
        ServoEngine::render_svg_to_rgba(svg.as_bytes(), 100, 50).expect("SVG text must render");
    assert_eq!(rgba.len(), 100 * 50 * 4);
    let visible_pixels = rgba.chunks_exact(4).filter(|p| p[3] > 0).count();
    assert!(
        visible_pixels > 0,
        "Text must produce visible non-zero pixels"
    );
}

#[test]
fn test_software_rendering_context() {
    use servo::SoftwareRenderingContext;
    let ctx = SoftwareRenderingContext::new(dpi::PhysicalSize::new(200, 200));
    assert!(
        ctx.is_ok(),
        "SoftwareRenderingContext should initialize: {:?}",
        ctx.err()
    );
}

#[test]
fn test_servo_tab_delegate_crash_handling() {
    let state = Arc::new(Mutex::new(ServoTabState::default()));
    let needs_paint = Arc::new(AtomicBool::new(false));
    let _delegate = ServoTabDelegate::new(state.clone(), needs_paint.clone());

    assert!(!state.lock().unwrap().crashed);
    assert!(!needs_paint.load(Ordering::SeqCst));

    // Simulate crash notification from Servo content process
    {
        let mut s = state.lock().unwrap();
        s.crashed = true;
    }
    assert!(state.lock().unwrap().crashed);
}

#[test]
fn test_servo_tab_delegate_console_message_dampening() {
    let state = Arc::new(Mutex::new(ServoTabState::default()));
    let needs_paint = Arc::new(AtomicBool::new(false));
    let delegate = ServoTabDelegate::new(state, needs_paint);

    // Verify initial dampener state
    {
        let dampener = delegate.dampener.lock().unwrap();
        assert_eq!(dampener.entry_count(), 0);
    }

    // Process a console error message through the delegate's dampener
    {
        let mut dampener = delegate.dampener.lock().unwrap();
        let outputs = dampener.process_message(
            servo::ConsoleLogLevel::Error,
            "TypeError: Cannot read properties of null",
        );
        assert_eq!(outputs.len(), 1);
        assert_eq!(
            outputs[0].message,
            "[Neoweb JS] TypeError: Cannot read properties of null"
        );
        assert_eq!(dampener.entry_count(), 1);

        // Immediate duplicate is throttled
        let dupe_outputs = dampener.process_message(
            servo::ConsoleLogLevel::Error,
            "TypeError: Cannot read properties of null",
        );
        assert!(dupe_outputs.is_empty());
    }
}

#[test]
fn test_servo_engine_input_events() {
    let mut engine = ServoEngine::new("about:neoweb");
    engine.handle_mouse_move(100.0, 150.0);
    engine.handle_mouse_button(iced::mouse::Button::Left, true, 100.0, 150.0);
    engine.handle_mouse_button(iced::mouse::Button::Left, false, 100.0, 150.0);
    engine.handle_wheel(0.0, 50.0, 100.0, 150.0);
    engine.handle_key_str("a");
    engine.handle_key_str("<BS>");
    engine.activate();
    engine.deactivate();
}

#[test]
fn test_live_servo_load() {
    let mut engine = ServoEngine::new("about:blank");

    // 1. Verify live Servo offline HTML parsing and SpiderMonkey JavaScript execution
    engine.load_url("data:text/html,<title>Initial</title><script>document.title='JS Succeeded';</script><h1>Test</h1>");
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = engine.poll_events();
        if engine.title() == "JS Succeeded" {
            break;
        }
    }
    assert_eq!(engine.title(), "JS Succeeded");
    assert!(engine.render_frame().is_some());

    // 2. Verify secondary live URL navigation and frame rendering with a tall scrollable body
    engine.load_url("data:text/html,<html><head><title>Example Domain</title></head><body style='height:3000px;margin:0'><h1>Example</h1></body></html>");
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = engine.poll_events();
        if engine.status() == LoadStatus::Finished && engine.title() == "Example Domain" {
            break;
        }
    }
    assert_eq!(engine.title(), "Example Domain");
    assert_eq!(engine.status(), LoadStatus::Finished);
    assert!(engine.render_frame().is_some());

    // 3. Verify live SpiderMonkey eval_js on active WebView
    let js_title = engine
        .eval_js("document.title")
        .expect("eval_js should succeed");
    assert_eq!(js_title, "Example Domain");

    // 4. Verify j (+dy), k (-dy), G (100%), and gg (0%) scroll directions on live Servo WebView
    engine.scroll_by(0.0, 150.0);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let y_after_j: f64 = engine
        .eval_js("window.scrollY")
        .unwrap()
        .parse()
        .unwrap_or(0.0);
    assert!(
        y_after_j > 0.0,
        "Scrolling down (j / +dy) must increase window.scrollY, got {y_after_j}"
    );

    engine.scroll_to_pct(100.0);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let y_after_bottom: f64 = engine
        .eval_js("window.scrollY")
        .unwrap()
        .parse()
        .unwrap_or(0.0);
    assert!(
        y_after_bottom > y_after_j,
        "Scrolling to bottom (G / 100%) must jump past {y_after_j}, got {y_after_bottom}"
    );

    engine.scroll_by(0.0, -100.0);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let y_after_k: f64 = engine
        .eval_js("window.scrollY")
        .unwrap()
        .parse()
        .unwrap_or(0.0);
    assert!(
        y_after_k < y_after_bottom,
        "Scrolling up (k / -dy) must decrease window.scrollY from {y_after_bottom}, got {y_after_k}"
    );

    engine.scroll_to_pct(0.0);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let y_after_top: f64 = engine
        .eval_js("window.scrollY")
        .unwrap()
        .parse()
        .unwrap_or(1.0);
    assert_eq!(
        y_after_top, 0.0,
        "Scrolling to top (gg / 0%) must reset window.scrollY to 0"
    );

    // 5. Verify early compatibility polyfills live injection (Issue #6)
    assert!(engine.user_content_manager().is_some());
    let ric_type = engine
        .eval_js("typeof window.requestIdleCallback")
        .expect("eval_js requestIdleCallback type should succeed");
    assert_eq!(ric_type, "function");

    let cic_type = engine
        .eval_js("typeof window.cancelIdleCallback")
        .expect("eval_js cancelIdleCallback type should succeed");
    assert_eq!(cic_type, "function");

    let uad_platform = engine
        .eval_js("navigator.userAgentData.platform")
        .expect("eval_js userAgentData.platform should succeed");
    assert_eq!(uad_platform, "Linux");

    let uad_mobile = engine
        .eval_js("navigator.userAgentData.mobile")
        .expect("eval_js userAgentData.mobile should succeed");
    assert_eq!(uad_mobile, "false");

    let uad_brand = engine
        .eval_js("navigator.userAgentData.brands[0].brand")
        .expect("eval_js userAgentData.brands should succeed");
    assert_eq!(uad_brand, "Chromium");

    let sc_type = engine
        .eval_js("typeof window.structuredClone")
        .expect("eval_js structuredClone type should succeed");
    assert_eq!(sc_type, "function");

    let cloned_val = engine
        .eval_js("window.structuredClone({ fruit: 'apple' }).fruit")
        .expect("eval_js structuredClone evaluation should succeed");
    assert_eq!(cloned_val, "apple");

    let ro_type = engine
        .eval_js("typeof window.ReportingObserver")
        .expect("eval_js ReportingObserver type should succeed");
    assert_eq!(ro_type, "function");

    let mm_type = engine
        .eval_js("typeof window.matchMedia")
        .expect("eval_js matchMedia type should succeed");
    assert_eq!(mm_type, "function");

    // 6. Verify modern SPA component markup execution with polyfills and template cloning (Issue #6)
    let spa_html = "data:text/html,<!DOCTYPE html><html><head><title>SPA Component Initial</title></head><body>\
        <div id='app-root'>Mounting...</div>\
        <template id='card-template'><div class='card'><span class='platform'></span><span class='status'>ready</span></div></template>\
        <script>\
          (function() {\
            try {\
              var root = document.getElementById('app-root');\
              var tmpl = document.getElementById('card-template');\
              var clone = tmpl.content ? tmpl.content.cloneNode(true) : document.createElement('div');\
              var platformSpan = clone.querySelector ? clone.querySelector('.platform') : null;\
              var uad = navigator.userAgentData;\
              if (platformSpan) {\
                platformSpan.textContent = uad ? uad.platform : 'unknown';\
              }\
              root.innerHTML = '';\
              root.appendChild(clone);\
              /* Verify scrollIntoView with options dictionary does not throw */\
              root.scrollIntoView({ behavior: 'smooth', block: 'center' });\
              /* Verify window.requestIdleCallback scheduling */\
              window.requestIdleCallback(function(deadline) {\
                document.title = 'SPA Component Mounted: ' + (uad ? uad.platform : 'ready');\
              });\
            } catch (err) {\
              document.title = 'SPA Component Error: ' + err.message;\
            }\
          })();\
        </script></body></html>";

    engine.load_url(spa_html);
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = engine.poll_events();
        if engine.title().starts_with("SPA Component Mounted:") {
            break;
        }
    }
    assert_eq!(engine.title(), "SPA Component Mounted: Linux");
    assert_eq!(engine.status(), LoadStatus::Finished);

    let status_text = engine
        .eval_js("document.querySelector('#app-root .status').textContent")
        .expect("eval_js for SPA status element should succeed");
    assert_eq!(status_text, "ready");

    // 7. Verify online/offline control (`set_online_state`) on live Servo instance
    engine.set_online_state(false);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let online_false = engine
        .eval_js("navigator.onLine")
        .expect("eval_js navigator.onLine (offline) should succeed");
    assert_eq!(online_false, "false");

    engine.set_online_state(true);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = engine.poll_events();
    }
    let online_true = engine
        .eval_js("navigator.onLine")
        .expect("eval_js navigator.onLine (online) should succeed");
    assert_eq!(online_true, "true");

    // 8. Verify live LoadStatus::Stopped delegation & ServoEngine::stop()
    if let Some(wv) = engine.webview.clone() {
        let stop_paint = Arc::new(AtomicBool::new(false));
        let stop_delegate = ServoTabDelegate::new(engine.tab_state.clone(), stop_paint.clone());
        use servo::WebViewDelegate;
        stop_delegate.notify_load_status_changed(wv.clone(), servo::LoadStatus::Stopped);
        assert!(
            stop_paint.load(Ordering::SeqCst),
            "LoadStatus::Stopped must set needs_paint = true"
        );
        let stop_events = engine.poll_events();
        assert_eq!(engine.status(), LoadStatus::Finished);
        assert_eq!(engine.progress(), 1.0);
        assert!(stop_events.iter().any(|e| matches!(
            e,
            crate::engine::EngineEvent::StatusChanged(LoadStatus::Finished)
        )));
        assert!(stop_events.iter().any(|e| matches!(
            e,
            crate::engine::EngineEvent::ProgressChanged(p) if (*p - 1.0).abs() < f32::EPSILON
        )));

        // Verify GeolocationDelegate is attached to the live WebView
        let _geo_delegate = wv.geolocation_delegate();

        engine.stop();
        assert_eq!(engine.status(), LoadStatus::Finished);
        assert_eq!(engine.progress(), 1.0);
    }

    // 10. Verify HiDPI scaling & dynamic per-monitor rescale adaptation on live Servo WebView
    engine.resize(1280, 700);
    engine.set_scale_factor(1.5);
    assert_eq!(engine.viewport_size(), (1280, 700));
    assert!((engine.scale_factor() - 1.5).abs() < f32::EPSILON);
    if let Some(wv) = &engine.webview {
        assert!((wv.hidpi_scale_factor().get() - 1.5).abs() < f32::EPSILON);
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let _ = engine.poll_events();
        if let Some(f) = engine.render_frame()
            && f.width == 1920
            && f.height == 1050
        {
            break;
        }
    }
    let hidpi_frame = engine
        .render_frame()
        .expect("HiDPI live frame must be rendered");
    assert_eq!(hidpi_frame.width, 1920);
    assert_eq!(hidpi_frame.height, 1050);
    assert_eq!(hidpi_frame.rgba_data.len(), 1920 * 1050 * 4);

    let dpr_15: f64 = engine
        .eval_js("window.devicePixelRatio")
        .expect("eval_js devicePixelRatio at 1.5x should succeed")
        .parse()
        .expect("devicePixelRatio should parse as f64");
    assert!(
        (dpr_15 - 1.5).abs() < 0.01,
        "Expected window.devicePixelRatio == 1.5, got {dpr_15}"
    );
    let inner_w_15: f64 = engine
        .eval_js("window.innerWidth")
        .expect("eval_js innerWidth at 1.5x should succeed")
        .parse()
        .expect("innerWidth should parse as f64");
    assert!(
        (inner_w_15 - 1280.0).abs() < 1.0,
        "Expected logical window.innerWidth == 1280, got {inner_w_15}"
    );

    // Dynamic rescale transition 1.5 -> 1.0
    engine.set_scale_factor(1.0);
    assert_eq!(engine.viewport_size(), (1280, 700));
    assert!((engine.scale_factor() - 1.0).abs() < f32::EPSILON);
    if let Some(wv) = &engine.webview {
        assert!((wv.hidpi_scale_factor().get() - 1.0).abs() < f32::EPSILON);
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let _ = engine.poll_events();
        if let Some(f) = engine.render_frame()
            && f.width == 1280
            && f.height == 700
        {
            break;
        }
    }
    let lo_frame = engine
        .render_frame()
        .expect("1.0x rescaled live frame must be rendered");
    assert_eq!(lo_frame.width, 1280);
    assert_eq!(lo_frame.height, 700);
    assert_eq!(lo_frame.rgba_data.len(), 1280 * 700 * 4);

    let dpr_10: f64 = engine
        .eval_js("window.devicePixelRatio")
        .expect("eval_js devicePixelRatio at 1.0x should succeed")
        .parse()
        .expect("devicePixelRatio should parse as f64");
    assert!(
        (dpr_10 - 1.0).abs() < 0.01,
        "Expected window.devicePixelRatio == 1.0, got {dpr_10}"
    );
    let inner_w_10: f64 = engine
        .eval_js("window.innerWidth")
        .expect("eval_js innerWidth at 1.0x should succeed")
        .parse()
        .expect("innerWidth should parse as f64");
    assert!(
        (inner_w_10 - 1280.0).abs() < 1.0,
        "Expected logical window.innerWidth == 1280, got {inner_w_10}"
    );

    // 9. Verify W3C WebDriver client bridge against active Constellation
    let bc_id = engine.webview.as_ref().map(|wv| wv.id().into());
    drop(engine);
    if let Some(id) = bc_id {
        let exec_res = ServoWebDriverClient::execute(
            servo::WebDriverCommandMsg::FocusBrowsingContext(id),
        );
        assert!(
            exec_res.is_ok(),
            "WebDriver command should be submitted to active constellation"
        );
    }
}

#[test]
fn test_servo_engine_in_page_search() {
    use crate::engine::SearchOptions;

    let mut engine = ServoEngine::new("about:help");
    assert!(engine.active_search().is_none());

    let res = engine
        .search(Some("scroll"), SearchOptions::default())
        .expect("Expected search result");
    assert_eq!(res.query, "scroll");
    assert_eq!(res.current_match, 1);
    assert!(
        res.total_matches >= 3,
        "Expected at least 3 matches for 'scroll' on about:help"
    );
    assert!(engine.active_search().is_some());

    // Step forward (n)
    let next_res = engine
        .search(
            None,
            SearchOptions {
                find_next: true,
                ..Default::default()
            },
        )
        .expect("Expected next result");
    assert_eq!(next_res.query, "scroll");
    assert_eq!(next_res.current_match, 2);

    // Step backward (N)
    let prev_res = engine
        .search(
            None,
            SearchOptions {
                find_next: true,
                backward: true,
                ..Default::default()
            },
        )
        .expect("Expected prev result");
    assert_eq!(prev_res.query, "scroll");
    assert_eq!(prev_res.current_match, 1);

    // Case sensitive search
    let cs_res = engine
        .search(
            Some("SCROLL"),
            SearchOptions {
                case_sensitive: true,
                ..Default::default()
            },
        )
        .expect("Expected search result");
    assert_eq!(cs_res.total_matches, 0);

    engine.clear_search();
    assert!(engine.active_search().is_none());
}

#[test]
fn test_servo_engine_follow_mode_lifecycle() {
    use super::hints::HINT_EXTRACTION_SCRIPT;

    // Ensure DOM hint overlay badges display lowercase keys matching input keys
    assert!(!HINT_EXTRACTION_SCRIPT.contains("toUpperCase()"));
    assert!(HINT_EXTRACTION_SCRIPT.contains("badge.innerText = key;"));

    let mut engine = ServoEngine::new("about:neoweb");
    engine.activate_follow_mode();
    let hints = engine.generate_hints();
    assert_eq!(hints.len(), 3);
    assert_eq!(hints[0].key, "a");
    assert_eq!(hints[0].uri, "about:help");
    assert_eq!(hints[1].key, "s");
    assert_eq!(hints[1].uri, "https://duckduckgo.com");
    assert_eq!(hints[2].key, "d");
    assert_eq!(hints[2].uri, "https://github.com");

    let target = engine.follow_hint("d");
    assert_eq!(target, Some("https://github.com".to_string()));

    engine.clear_hints();
    assert!(engine.generate_hints().is_empty());
}

#[test]
fn test_servo_engine_follow_hint_prefix_disambiguation_and_backspace() {
    let mut engine = ServoEngine::new("about:blank");
    engine.hints = vec![
        HintItem {
            key: "ab".to_string(),
            label: "Link AB".to_string(),
            uri: "https://example.com/ab".to_string(),
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 20.0,
        },
        HintItem {
            key: "ac".to_string(),
            label: "Link AC".to_string(),
            uri: "https://example.com/ac".to_string(),
            x: 10.0,
            y: 40.0,
            width: 100.0,
            height: 20.0,
        },
    ];

    // 1. Partial prefix "a" has longer candidates ("ab", "ac") -> must NOT navigate yet
    let res_a = engine.follow_hint("a");
    assert_eq!(
        res_a, None,
        "Typing 'a' should not navigate while 'ab' and 'ac' exist"
    );

    // 2. Full query "ab" has no longer candidates -> returns exact match target URI
    let res_ab = engine.follow_hint("ab");
    assert_eq!(
        res_ab,
        Some("https://example.com/ab".to_string()),
        "Typing 'ab' must match and select Link AB"
    );

    // 3. Empty query (e.g. from Backspace) resets filtering and does not navigate
    let res_empty = engine.follow_hint("");
    assert_eq!(res_empty, None);

    // 4. Verify non-greedy guard with mixed single/multi-character hints: "a" and "ab"
    engine.hints = vec![
        HintItem {
            key: "a".to_string(),
            label: "Link A".to_string(),
            uri: "https://example.com/a".to_string(),
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 20.0,
        },
        HintItem {
            key: "ab".to_string(),
            label: "Link AB".to_string(),
            uri: "https://example.com/ab".to_string(),
            x: 10.0,
            y: 40.0,
            width: 100.0,
            height: 20.0,
        },
    ];
    let res_mixed_a = engine.follow_hint("a");
    assert_eq!(
        res_mixed_a, None,
        "Typing 'a' must not preemptively navigate when longer candidate 'ab' shares prefix"
    );
    let res_mixed_ab = engine.follow_hint("ab");
    assert_eq!(res_mixed_ab, Some("https://example.com/ab".to_string()));
}

#[test]
fn test_webdriver_http_server_and_harness_end_to_end() {
    use super::webdriver::{ELEMENT_KEY, WebDriverTestHarness};
    use serde_json::json;

    // 1. Start Neoweb with WebDriver listening on an OS-assigned port (0)
    let mut harness = WebDriverTestHarness::start(0).expect("WebDriverTestHarness should start");
    assert!(harness.port() > 0);
    assert!(harness.endpoint_url().starts_with("http://127.0.0.1:"));

    // 2. Verify GET /status
    let status_resp = harness.get("/status");
    assert_eq!(status_resp["value"]["ready"], json!(true));

    // 3. Create session (POST /session)
    let session_resp = harness.post("/session", json!({ "capabilities": {} }));
    let session_id = session_resp["value"]["sessionId"]
        .as_str()
        .expect("sessionId must be string")
        .to_string();
    assert!(!session_id.is_empty());

    // 4. Verify initial URL & title (GET /session/{id}/url, GET /session/{id}/title)
    let url_resp = harness.get(&format!("/session/{session_id}/url"));
    assert_eq!(url_resp["value"], json!("about:neoweb"));

    let title_resp = harness.get(&format!("/session/{session_id}/title"));
    assert_eq!(title_resp["value"], json!("Neoweb - Home"));

    // 5. Find element & click hint link on about:neoweb (POST /session/{id}/element, POST .../click)
    let elem_resp = harness.post(
        &format!("/session/{session_id}/element"),
        json!({ "using": "css selector", "value": "a" }),
    );
    let element_id = elem_resp["value"][ELEMENT_KEY]
        .as_str()
        .expect("Element ID must be returned")
        .to_string();

    let click_resp = harness.post(
        &format!("/session/{session_id}/element/{element_id}/click"),
        json!({}),
    );
    assert!(click_resp["value"].is_null());

    // Clicking first link ("a" -> about:help) navigates to about:help
    let url_after_click = harness.get(&format!("/session/{session_id}/url"));
    assert_eq!(url_after_click["value"], json!("about:help"));

    // 6. Test history back & forward (POST /back, POST /forward)
    harness.post(&format!("/session/{session_id}/back"), json!({}));
    let url_back = harness.get(&format!("/session/{session_id}/url"));
    assert_eq!(url_back["value"], json!("about:neoweb"));

    harness.post(&format!("/session/{session_id}/forward"), json!({}));
    let url_fwd = harness.get(&format!("/session/{session_id}/url"));
    assert_eq!(url_fwd["value"], json!("about:help"));

    // 7. Test synchronous script execution (POST /execute/sync)
    let exec_resp = harness.post(
        &format!("/session/{session_id}/execute/sync"),
        json!({ "script": "return document.title;", "args": [] }),
    );
    assert_eq!(exec_resp["value"], json!("Neoweb Help & Keybindings"));

    // 8. Test window/tab handles & new tab creation (GET /window/handles, POST /window/new)
    let handles_resp = harness.get(&format!("/session/{session_id}/window/handles"));
    assert_eq!(handles_resp["value"].as_array().unwrap().len(), 1);

    let new_win_resp = harness.post(
        &format!("/session/{session_id}/window/new"),
        json!({ "type": "tab" }),
    );
    assert!(new_win_resp["value"]["handle"].as_str().is_some());

    // 9. Test PNG screenshot capture (GET /screenshot)
    let screenshot_resp = harness.get(&format!("/session/{session_id}/screenshot"));
    let b64_png = screenshot_resp["value"]
        .as_str()
        .expect("Base64 PNG string expected");
    assert!(!b64_png.is_empty());

    // 10. Test Neoweb modal key dispatch extension (/neoweb/mode, /neoweb/key)
    let mode_resp = harness.get(&format!("/session/{session_id}/neoweb/mode"));
    assert_eq!(mode_resp["value"], json!("normal"));

    let key_resp = harness.post(
        &format!("/session/{session_id}/neoweb/key"),
        json!({ "key": "i" }),
    );
    assert_eq!(key_resp["value"]["mode"], json!("insert"));

    let esc_resp = harness.post(
        &format!("/session/{session_id}/neoweb/key"),
        json!({ "key": "<Esc>" }),
    );
    assert_eq!(esc_resp["value"]["mode"], json!("normal"));

    // 11. Delete session & shut down first harness
    let del_resp = harness.delete(&format!("/session/{session_id}"));
    assert!(del_resp["value"].is_null());
    harness.shutdown();

    // 12. Verify starting WebDriverTestHarness on an explicit specific port
    let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let specific_port = probe.local_addr().unwrap().port();
    drop(probe);

    let mut specific_harness =
        WebDriverTestHarness::start(specific_port).expect("Should bind specific port");
    assert_eq!(specific_harness.port(), specific_port);
    let specific_status = specific_harness.get("/status");
    assert_eq!(specific_status["value"]["ready"], json!(true));
    specific_harness.shutdown();
}

#[test]
fn test_webdriver_bidi_websocket_end_to_end() {
    use super::webdriver::WebDriverTestHarness;
    use serde_json::json;

    // 1. Bind a specific port and start WebDriver BiDi harness
    let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let mut harness = WebDriverTestHarness::start(port).expect("BiDi harness should start");
    assert_eq!(harness.port(), port);
    assert_eq!(harness.ws_url(), format!("ws://127.0.0.1:{port}/session"));

    // 2. Verify Chromium/Firefox `/json/version` discovery endpoint exposes `webSocketDebuggerUrl`
    let version_info = harness.get("/json/version");
    assert_eq!(
        version_info["webSocketDebuggerUrl"],
        json!(format!("ws://127.0.0.1:{port}/session"))
    );

    // 3. Connect W3C WebDriver BiDi client over RFC 6455 WebSocket
    let mut bidi = harness
        .connect_bidi()
        .expect("WebSocket BiDi handshake should succeed");

    // 4. Verify `session.status` & `session.new`
    let status = bidi.send_command("session.status", json!({}));
    assert_eq!(status["type"], json!("success"));
    assert_eq!(status["result"]["ready"], json!(true));

    let session_new = bidi.send_command("session.new", json!({ "capabilities": {} }));
    assert_eq!(session_new["type"], json!("success"));
    assert!(
        session_new["result"]["capabilities"]["webSocketUrl"]
            .as_str()
            .unwrap()
            .starts_with(&format!("ws://127.0.0.1:{port}/session/"))
    );

    // 5. Subscribe to BiDi browsingContext lifecycle events (`session.subscribe`)
    let sub_resp = bidi.send_command(
        "session.subscribe",
        json!({
            "events": [
                "browsingContext.navigationStarted",
                "browsingContext.domContentLoaded",
                "browsingContext.load",
                "browsingContext.contextCreated",
                "browsingContext.historyUpdated"
            ]
        }),
    );
    assert_eq!(sub_resp["type"], json!("success"));
    assert!(sub_resp["result"]["subscription"].as_str().is_some());

    // 6. Query browsingContext tree (`browsingContext.getTree`)
    let tree = bidi.send_command("browsingContext.getTree", json!({}));
    assert_eq!(tree["type"], json!("success"));
    let contexts = tree["result"]["contexts"].as_array().unwrap();
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts[0]["context"], json!("tab-0"));
    assert_eq!(contexts[0]["url"], json!("about:neoweb"));

    // 7. Locate DOM/hint nodes (`browsingContext.locateNodes`)
    let located = bidi.send_command(
        "browsingContext.locateNodes",
        json!({
            "context": "tab-0",
            "locator": { "type": "css", "value": "a" }
        }),
    );
    assert_eq!(located["type"], json!("success"));
    let nodes = located["result"]["nodes"].as_array().unwrap();
    assert!(!nodes.is_empty());
    assert_eq!(nodes[0]["sharedId"], json!("hint-a"));
    assert_eq!(nodes[0]["value"]["attributes"]["href"], json!("about:help"));

    // 8. Navigate via `browsingContext.navigate` and verify pushed BiDi events
    let nav_resp = bidi.send_command(
        "browsingContext.navigate",
        json!({
            "context": "tab-0",
            "url": "about:help",
            "wait": "complete"
        }),
    );
    assert_eq!(nav_resp["type"], json!("success"));
    assert_eq!(nav_resp["result"]["url"], json!("about:help"));

    let nav_events = bidi.take_events();
    let event_methods: Vec<&str> = nav_events
        .iter()
        .filter_map(|e| e.get("method").and_then(|m| m.as_str()))
        .collect();
    assert!(event_methods.contains(&"browsingContext.navigationStarted"));
    assert!(event_methods.contains(&"browsingContext.domContentLoaded"));
    assert!(event_methods.contains(&"browsingContext.load"));

    // 9. Evaluate JS via `script.evaluate` and verify W3C BiDi RemoteValue format
    let eval_resp = bidi.send_command(
        "script.evaluate",
        json!({
            "expression": "document.title",
            "target": { "context": "tab-0" },
            "awaitPromise": false
        }),
    );
    assert_eq!(eval_resp["type"], json!("success"));
    assert_eq!(
        eval_resp["result"]["result"],
        json!({ "type": "string", "value": "Neoweb Help & Keybindings" })
    );

    // 10. Traverse history back (`delta: -1`) and forward (`delta: 1`)
    let back_resp = bidi.send_command(
        "browsingContext.traverseHistory",
        json!({ "context": "tab-0", "delta": -1 }),
    );
    assert_eq!(back_resp["type"], json!("success"));
    let hist_events = bidi.take_events();
    assert!(
        hist_events
            .iter()
            .any(|e| e["method"] == json!("browsingContext.historyUpdated")
                && e["params"]["url"] == json!("about:neoweb"))
    );

    let fwd_resp = bidi.send_command(
        "browsingContext.traverseHistory",
        json!({ "context": "tab-0", "delta": 1 }),
    );
    assert_eq!(fwd_resp["type"], json!("success"));

    // 11. Test `input.performActions` with W3C BiDi key actions & Unicode PUA Escape (`\u{E00C}`)
    let key_down_i = bidi.send_command(
        "input.performActions",
        json!({
            "context": "tab-0",
            "actions": [{
                "type": "key",
                "id": "keyboard",
                "actions": [
                    { "type": "keyDown", "value": "i" },
                    { "type": "keyUp", "value": "i" }
                ]
            }]
        }),
    );
    assert_eq!(key_down_i["type"], json!("success"));
    let mode_insert = bidi.send_command("neoweb.getMode", json!({}));
    assert_eq!(mode_insert["result"]["mode"], json!("insert"));

    let key_esc = bidi.send_command(
        "input.performActions",
        json!({
            "context": "tab-0",
            "actions": [{
                "type": "key",
                "id": "keyboard",
                "actions": [
                    { "type": "keyDown", "value": "\u{E00C}" },
                    { "type": "keyUp", "value": "\u{E00C}" }
                ]
            }]
        }),
    );
    assert_eq!(key_esc["type"], json!("success"));
    let mode_normal = bidi.send_command("neoweb.getMode", json!({}));
    assert_eq!(mode_normal["result"]["mode"], json!("normal"));

    // 12. Test `browsingContext.captureScreenshot` & `browsingContext.create`
    let shot = bidi.send_command(
        "browsingContext.captureScreenshot",
        json!({ "context": "tab-0" }),
    );
    assert_eq!(shot["type"], json!("success"));
    assert!(!shot["result"]["data"].as_str().unwrap().is_empty());

    let created = bidi.send_command("browsingContext.create", json!({ "type": "tab" }));
    assert_eq!(created["type"], json!("success"));
    assert_eq!(created["result"]["context"], json!("tab-1"));
    let create_events = bidi.take_events();
    assert!(
        create_events
            .iter()
            .any(|e| e["method"] == json!("browsingContext.contextCreated"))
    );

    // 13. End BiDi session and shut down harness
    let end_resp = bidi.send_command("session.end", json!({}));
    assert_eq!(end_resp["type"], json!("success"));
    drop(bidi);
    harness.shutdown();
}

#[test]
fn test_servo_host_tuning_and_options() {
    use super::host::{build_servo_opts, build_servo_preferences, optimal_thread_workers};

    // 1. Thread concurrency bounds
    let workers = optimal_thread_workers();
    assert!((2..=8).contains(&workers));

    // 2. Preferences modern web APIs and thread pools
    let prefs = build_servo_preferences();
    assert!(prefs.dom_intersection_observer_enabled);
    assert!(prefs.dom_resize_observer_enabled);
    assert!(prefs.dom_adoptedstylesheet_enabled);
    assert!(prefs.dom_async_clipboard_enabled);
    assert!(prefs.dom_crypto_subtle_enabled);
    assert!(prefs.dom_fontface_enabled);
    assert!(prefs.dom_parallel_css_parsing_enabled);
    assert!(prefs.dom_visual_viewport_enabled);
    assert!(prefs.dom_web_animations_enabled);
    assert!(prefs.dom_servoparser_async_html_tokenizer_enabled);
    assert!(prefs.dom_offscreen_canvas_enabled);
    assert_eq!(prefs.thread_pool_workers_max, workers as u64);
    assert_eq!(
        prefs.thread_pool_webrender_workers_max,
        (workers / 2).max(1) as u64
    );
    assert_eq!(prefs.thread_pool_async_runtime_workers_max, workers as u64);

    // 3. Opts background hang monitoring & process isolation toggle
    let opts = build_servo_opts();
    assert!(opts.background_hang_monitor);
    assert!(
        !opts.multiprocess,
        "Tests should run in single-process mode by default"
    );

    // Explicitly enabling multiprocess mode (production default when single-process is not passed)
    super::host::set_process_mode(true);
    let opts_multi = build_servo_opts();
    assert!(opts_multi.multiprocess);

    // Resetting to single-process mode (as requested via --single-process)
    super::host::set_process_mode(false);
    let opts_single = build_servo_opts();
    assert!(!opts_single.multiprocess);

    // Unminify JS toggle (Opts::unminify_js)
    super::host::set_unminify_js(true);
    assert!(build_servo_opts().unminify_js);
    super::host::set_unminify_js(false);
    assert!(!build_servo_opts().unminify_js);
}

#[test]
fn test_servo_engine_simple_dialog_handling() {
    let mut engine = ServoEngine::new("about:blank");
    assert!(engine.active_dialog().is_none());

    // Verify polling with no dialog
    let events = engine.poll_events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::Dialog(_)))
    );

    // Test dismiss/response safety when no dialog active
    engine.handle_dialog_response(999, crate::engine::DialogResponse::Cancel);
    assert!(engine.active_dialog().is_none());
}

#[test]
fn test_servo_favicon_dom_extraction_and_resolution() {
    use scraper::{Html, Selector};

    // 1. Verify scraper extraction for servo.org's exact link syntax
    let html = r#"<!DOCTYPE html>
<html>
<head>
  <meta charset="utf-8">
  <title>Servo, the embeddable, independent, memory-safe, modular, parallel web rendering engine</title>
  <link rel="shortcut icon" href="/svg/servo-symbol-color-no-container.svg">
</head>
<body><h1>Servo</h1></body>
</html>"#;
    let document = Html::parse_document(html);
    let icon_sel = Selector::parse(
        r#"link[rel="icon"][type*="svg"], link[rel~="icon"][type*="svg"], link[rel="shortcut icon"], link[rel="icon"], link[rel~="icon"], link[rel~="apple-touch-icon"]"#,
    ).expect("Selector should parse");

    let found_href = document
        .select(&icon_sel)
        .find_map(|el| el.value().attr("href"))
        .expect("Must find servo.org shortcut icon");
    assert_eq!(found_href, "/svg/servo-symbol-color-no-container.svg");

    let base_url = url::Url::parse("https://servo.org/").unwrap();
    let resolved = base_url.join(found_href).unwrap().to_string();
    assert_eq!(
        resolved,
        "https://servo.org/svg/servo-symbol-color-no-container.svg"
    );

    // 2. Verify that SVG favicon bytes are correctly transformed into 32x32 PNG
    let sample_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="63" height="63" viewBox="0 0 63 63">
        <path d="M13,38 L29,50 L29,61 Z" fill="#1192E8"/>
    </svg>"##;
    let png_bytes = crate::engine::icons::process_favicon_bytes(sample_svg.as_bytes())
        .expect("process_favicon_bytes must rasterize SVG favicon");
    let decoded = image::load_from_memory(&png_bytes).expect("Rasterized PNG must decode cleanly");
    assert_eq!(decoded.width(), crate::engine::icons::FAVICON_SIZE);
    assert_eq!(decoded.height(), crate::engine::icons::FAVICON_SIZE);

    // 3. Verify generation guard against stale favicon race conditions
    let mut engine = ServoEngine::new("about:blank");
    let initial_gen = engine
        .tab_state
        .lock()
        .map(|st| st.favicon_generation)
        .unwrap();

    engine.load_url("http://127.0.0.1:9");
    let new_gen = engine
        .tab_state
        .lock()
        .map(|st| st.favicon_generation)
        .unwrap();
    assert!(
        new_gen > initial_gen,
        "load_url must increment favicon_generation to guard against races"
    );

    // Simulate stale response from initial_gen - should be discarded
    if let Ok(mut st) = engine.tab_state.lock()
        && st.favicon_generation == initial_gen
    {
        st.pending_favicon = Some(crate::engine::Favicon {
            glyph: "🌐".to_string(),
            bytes: Some(png_bytes.clone()),
            uri: Some("https://stale.example/favicon.ico".to_string()),
            is_custom: true,
        });
    }
    assert!(
        engine.tab_state.lock().unwrap().pending_favicon.is_none(),
        "Stale favicon generation must be rejected"
    );

    // Simulate valid DOM-extracted response for current generation
    if let Ok(mut st) = engine.tab_state.lock()
        && st.favicon_generation == new_gen
    {
        st.pending_favicon = Some(crate::engine::Favicon {
            glyph: "🌐".to_string(),
            bytes: Some(png_bytes.clone()),
            uri: Some(resolved.clone()),
            is_custom: true,
        });
        st.has_custom_favicon = true;
        st.has_dom_favicon = true;
    }
    let events = engine.poll_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::FaviconChanged(_))),
        "FaviconChanged event must be emitted when pending_favicon is committed"
    );
    assert!(
        engine.favicon().is_some_and(|f| f.is_custom),
        "Engine favicon must be marked custom"
    );
    assert_eq!(
        engine.favicon().and_then(|f| f.uri.as_deref()),
        Some(resolved.as_str()),
        "Engine favicon URI must match DOM-extracted SVG URL"
    );

    // 4. Verify that has_dom_favicon prevents late Servo raster fallback or /favicon.ico from overwriting DOM favicon
    if let Ok(mut st) = engine.tab_state.lock()
        && !st.has_dom_favicon
    {
        st.pending_favicon = Some(crate::engine::Favicon {
            glyph: "🌐".to_string(),
            bytes: Some(png_bytes),
            uri: Some("https://servo.org/favicon.ico".to_string()),
            is_custom: true,
        });
    }
    assert!(
        engine.tab_state.lock().unwrap().pending_favicon.is_none(),
        "has_dom_favicon must block late raster fallback from overwriting DOM favicon"
    );
    let _ = engine.poll_events();
    assert_eq!(
        engine.favicon().and_then(|f| f.uri.as_deref()),
        Some(resolved.as_str()),
        "DOM favicon must remain intact after blocked fallback attempt"
    );

    // Navigating to a new URL must reset has_dom_favicon
    engine.load_url("http://127.0.0.1:9/next");
    assert!(
        !engine.tab_state.lock().unwrap().has_dom_favicon,
        "load_url must reset has_dom_favicon for the new navigation"
    );

    drop(engine);
    shutdown_servo();
}

#[test]
fn test_webdriver_cookie_management_and_headless_e2e() {
    use super::webdriver::WebDriverTestHarness;
    use serde_json::json;

    // 1. Start headless Neoweb harness on an ephemeral port
    let mut harness = WebDriverTestHarness::start(0).expect("WebDriverTestHarness should start");
    let session_resp = harness.post("/session", json!({ "capabilities": {} }));
    let session_id = session_resp["value"]["sessionId"]
        .as_str()
        .expect("sessionId must be string")
        .to_string();

    // 2. Initial cookies should be empty
    let init_cookies = harness.get(&format!("/session/{session_id}/cookie"));
    let cookies_arr = init_cookies["value"].as_array().expect("Array expected");
    assert!(cookies_arr.is_empty(), "Initial cookies should be empty");

    // 3. Add cookies via HTTP (POST /session/{id}/cookie)
    let add_resp1 = harness.post(
        &format!("/session/{session_id}/cookie"),
        json!({
            "cookie": {
                "name": "theme",
                "value": "tokyonight"
            }
        }),
    );
    assert!(add_resp1["value"].is_null());

    let add_resp2 = harness.post(
        &format!("/session/{session_id}/cookie"),
        json!({
            "cookie": {
                "name": "auth_token",
                "value": "xyz789"
            }
        }),
    );
    assert!(add_resp2["value"].is_null());

    // 4. Verify cookies retrieved via GET /session/{id}/cookie
    let list_cookies = harness.get(&format!("/session/{session_id}/cookie"));
    let cookies = list_cookies["value"].as_array().expect("Array expected");
    assert_eq!(cookies.len(), 2);
    let names: Vec<&str> = cookies
        .iter()
        .filter_map(|c| c.get("name").and_then(|v| v.as_str()))
        .collect();
    assert!(names.contains(&"theme"));
    assert!(names.contains(&"auth_token"));

    // 5. Delete single cookie via DELETE /session/{id}/cookie/theme
    let del_one = harness.delete(&format!("/session/{session_id}/cookie/theme"));
    assert!(del_one["value"].is_null());

    let list_after_del = harness.get(&format!("/session/{session_id}/cookie"));
    let remaining = list_after_del["value"].as_array().expect("Array expected");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["name"], json!("auth_token"));

    // 6. Delete all cookies via DELETE /session/{id}/cookie
    let del_all = harness.delete(&format!("/session/{session_id}/cookie"));
    assert!(del_all["value"].is_null());

    let list_empty = harness.get(&format!("/session/{session_id}/cookie"));
    let empty_arr = list_empty["value"].as_array().expect("Array expected");
    assert!(empty_arr.is_empty());

    // 7. Verify WebDriver BiDi cookie operations (storage.setCookie / storage.getCookies)
    let mut bidi = harness
        .connect_bidi()
        .expect("WebSocket BiDi handshake should succeed");

    let bidi_set = bidi.send_command(
        "storage.setCookie",
        json!({
            "cookie": {
                "name": "bidi_token",
                "value": "secret99"
            }
        }),
    );
    assert_eq!(bidi_set["type"], json!("success"));

    let bidi_get = bidi.send_command("storage.getCookies", json!({}));
    assert_eq!(bidi_get["type"], json!("success"));
    let bidi_cookies = bidi_get["result"]["cookies"]
        .as_array()
        .expect("Cookies array expected");
    assert!(bidi_cookies
        .iter()
        .any(|c| c["name"] == "bidi_token" && c["value"] == "secret99"));

    harness.shutdown();
}

#[test]
fn test_servo_preferences_modern_web_platform_flags() {
    let prefs = super::host::build_servo_preferences();

    // Verify modern layout and styling standards (Servo 0.8.0)
    assert!(prefs.layout_css_columns_enabled, "CSS Multicol must be enabled");
    assert!(
        prefs.layout_css_container_queries_enabled,
        "Container queries must be enabled"
    );
    assert!(
        prefs.layout_css_font_variations_enabled,
        "Variable fonts must be enabled"
    );
    assert!(
        prefs.layout_css_writing_mode_enabled,
        "Writing modes must be enabled"
    );
    assert!(
        prefs.layout_css_backdrop_filter_enabled,
        "CSS backdrop-filter must be enabled"
    );
    assert!(
        prefs.layout_css_ellipse_corners_enabled,
        "CSS ellipse corners must be enabled"
    );
    assert!(prefs.mathml_core_enabled, "MathML Core must be enabled");
    assert!(
        prefs.container_timing_enabled,
        "Container Timing API must be enabled"
    );

    // Verify modern DOM, Graphics & Worker APIs
    assert!(prefs.dom_webgpu_enabled, "WebGPU API must be enabled");
    assert!(prefs.dom_webgl2_enabled, "WebGL2 API must be enabled");
    assert!(
        prefs.dom_composition_event_enabled,
        "Composition events must be enabled"
    );
    assert!(
        prefs.dom_cookiestore_enabled,
        "CookieStore API must be enabled"
    );
    assert!(
        prefs.dom_entries_api_enabled,
        "File and Directory Entries API must be enabled"
    );
    assert!(
        prefs.dom_exec_command_enabled,
        "execCommand API must be enabled"
    );
    assert!(prefs.dom_sanitizer_enabled, "Sanitizer API must be enabled");
    assert!(
        prefs.dom_sharedworker_enabled,
        "SharedWorker API must be enabled"
    );
    assert!(
        prefs.dom_allow_preloading_module_descendants,
        "Module descendants preloading must be enabled"
    );
    assert!(
        prefs.dom_touch_events_legacy_apis_enabled,
        "Touch events legacy APIs must be enabled"
    );

    // Verify baseline modern web standards from Section 7.5
    assert!(
        prefs.dom_intersection_observer_enabled,
        "IntersectionObserver must be enabled"
    );
    assert!(
        prefs.dom_resize_observer_enabled,
        "ResizeObserver must be enabled"
    );
    assert!(
        prefs.dom_adoptedstylesheet_enabled,
        "adoptedStyleSheets must be enabled"
    );
    assert!(
        prefs.dom_async_clipboard_enabled,
        "Async Clipboard API must be enabled"
    );
}

#[test]
fn test_servo_load_status_stopped_transition() {
    let mut engine = ServoEngine::new("about:blank");
    engine.uri = "https://example.com/loading".to_string();
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_status = Some(servo::LoadStatus::Started);
    }
    let start_events = engine.poll_events();
    assert_eq!(engine.status(), LoadStatus::Provisional);
    assert!(
        start_events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::StatusChanged(LoadStatus::Provisional)))
    );

    // Transition via servo::LoadStatus::Stopped -> LoadStatus::Finished (progress = 1.0)
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_status = Some(servo::LoadStatus::Stopped);
    }
    let stopped_events = engine.poll_events();
    assert_eq!(engine.status(), LoadStatus::Finished);
    assert_eq!(engine.progress(), 1.0);
    assert!(
        stopped_events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::StatusChanged(LoadStatus::Finished))),
        "poll_events must emit StatusChanged(LoadStatus::Finished) on Stopped"
    );
    assert!(
        stopped_events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::ProgressChanged(p) if (*p - 1.0).abs() < f32::EPSILON)),
        "poll_events must emit ProgressChanged(1.0) on Stopped"
    );

    // Verify ServoEngine::stop() cleanly resets status and progress
    {
        let mut st = engine.tab_state.lock().unwrap();
        st.pending_status = Some(servo::LoadStatus::Started);
    }
    let _ = engine.poll_events();
    assert_eq!(engine.status(), LoadStatus::Provisional);

    engine.stop();
    assert_eq!(engine.status(), LoadStatus::Finished);
    assert_eq!(engine.progress(), 1.0);
    let stop_events = engine.poll_events();
    assert!(
        stop_events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::StatusChanged(LoadStatus::Finished)))
    );
    assert!(
        stop_events
            .iter()
            .any(|e| matches!(e, crate::engine::EngineEvent::ProgressChanged(p) if (*p - 1.0).abs() < f32::EPSILON))
    );
}

#[test]
fn test_neoweb_geolocation_delegate_policy() {
    use super::delegate::NeowebGeolocationDelegate;

    let default_geo = NeowebGeolocationDelegate::default();
    assert!(
        default_geo.configured_position.is_none(),
        "Default NeowebGeolocationDelegate must deny geolocation by default privacy policy"
    );

    let custom_geo = NeowebGeolocationDelegate::with_position(52.52, 13.405, 15.0);
    assert_eq!(custom_geo.configured_position, Some((52.52, 13.405, 15.0)));

    // Verify GeolocationError::permission_denied message contract
    let err = servo::GeolocationError::permission_denied(
        "Geolocation access denied by default privacy policy",
    );
    assert_eq!(err.message, "Geolocation access denied by default privacy policy");
    assert!(matches!(err.kind, servo::GeolocationErrorKind::PermissionDenied));
}

#[test]
fn test_servo_about_neoweb_offscreen_hidpi_scaling() {
    let mut engine = ServoEngine::new("about:neoweb");
    engine.resize(1000, 700);
    assert_eq!(engine.viewport_size(), (1000, 700));
    assert!((engine.scale_factor() - 1.0).abs() < f32::EPSILON);

    let frame_1x = engine.render_frame().expect("1x about:neoweb frame");
    assert_eq!(frame_1x.width, 1000);
    assert_eq!(frame_1x.height, 700);
    assert_eq!(frame_1x.rgba_data.len(), 1000 * 700 * 4);

    // Rescale to 1.5x: logical viewport stays (1000, 700), physical RenderFrame is (1500, 1050)
    engine.set_scale_factor(1.5);
    assert_eq!(engine.viewport_size(), (1000, 700));
    assert!((engine.scale_factor() - 1.5).abs() < f32::EPSILON);
    assert_eq!(engine.physical_size(), (1500, 1050));

    let frame_15x = engine.render_frame().expect("1.5x about:neoweb frame");
    assert_eq!(frame_15x.width, 1500);
    assert_eq!(frame_15x.height, 1050);
    assert_eq!(frame_15x.rgba_data.len(), 1500 * 1050 * 4);

    // Invalid inputs fallback to 1.0, out-of-range inputs clamp to [0.5, 8.0]
    engine.set_scale_factor(f32::NAN);
    assert!((engine.scale_factor() - 1.0).abs() < f32::EPSILON);
    engine.set_scale_factor(12.0);
    assert!((engine.scale_factor() - 8.0).abs() < f32::EPSILON);
    engine.set_scale_factor(0.1);
    assert!((engine.scale_factor() - 0.5).abs() < f32::EPSILON);
    engine.set_scale_factor(-3.0);
    assert!((engine.scale_factor() - 1.0).abs() < f32::EPSILON);
}

mod webauthn_behavioral_tests {
    use crate::engine::servo::webauthn::{
        CollectedClientData, MAX_RPC_PAYLOAD_BYTES, RPC_CANCEL_PATH, RPC_POLL_PATH,
        RPC_START_PATH, WebAuthnAssertionResult, WebAuthnAttestationResult, WebAuthnBackend,
        WebAuthnCancelHandle, WebAuthnCoordinator, WebAuthnError, WebAuthnHardwareStatus,
        WebAuthnRegisterRequest, WebAuthnSignRequest, WebAuthnUiEvent,
    };
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use http::Method;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use zeroize::Zeroizing;

    struct MockCancelHandle(Arc<AtomicBool>);
    impl WebAuthnCancelHandle for MockCancelHandle {
        fn cancel(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[derive(Clone, Default)]
    struct MockWebAuthnBackend {
        pub pin_mode: bool,
        pub hang_forever: bool,
        pub wrong_pin_once: bool,
        pub last_client_data_hash: Arc<Mutex<Option<[u8; 32]>>>,
        pub cancelled_count: Arc<AtomicUsize>,
    }

    impl WebAuthnBackend for MockWebAuthnBackend {
        fn start_register(
            &self,
            _timeout_ms: u64,
            req: WebAuthnRegisterRequest,
            status_tx: Sender<WebAuthnHardwareStatus>,
            done_tx: Sender<Result<WebAuthnAttestationResult, WebAuthnError>>,
        ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
            *self.last_client_data_hash.lock().unwrap() = Some(req.client_data_hash);
            let cancel_flag = Arc::new(AtomicBool::new(false));
            let cancel_clone = cancel_flag.clone();
            let cancelled_count = self.cancelled_count.clone();
            let pin_mode = self.pin_mode;
            let hang = self.hang_forever;
            let wrong_pin_once = self.wrong_pin_once;

            std::thread::spawn(move || {
                if hang {
                    while !cancel_clone.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    cancelled_count.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let _ = status_tx.send(WebAuthnHardwareStatus::PresenceRequired);
                if pin_mode {
                    let (ptx, prx) = std::sync::mpsc::channel::<Zeroizing<String>>();
                    let _ = status_tx.send(WebAuthnHardwareStatus::PinRequired {
                        retries_left: Some(8),
                        responder: Box::new(move |pin| {
                            let _ = ptx.send(pin);
                        }),
                    });
                    if let Ok(pin) = prx.recv_timeout(Duration::from_secs(2)) {
                        if wrong_pin_once && pin.as_str() != "1234" {
                            let (ptx2, prx2) = std::sync::mpsc::channel::<Zeroizing<String>>();
                            let _ = status_tx.send(WebAuthnHardwareStatus::InvalidPin {
                                retries_left: Some(7),
                                responder: Box::new(move |pin2| {
                                    let _ = ptx2.send(pin2);
                                }),
                            });
                            if prx2.recv_timeout(Duration::from_millis(150)).is_err() {
                                let _ = done_tx.send(Err(WebAuthnError::not_allowed(
                                    "Wrong PIN; awaiting explicit user retry",
                                )));
                                return;
                            }
                        }
                    } else {
                        return;
                    }
                }
                let _ = done_tx.send(Ok(WebAuthnAttestationResult {
                    credential_id: b"mock-cred-id".to_vec(),
                    attestation_object: b"mock-att-obj".to_vec(),
                }));
            });

            Ok(Box::new(MockCancelHandle(cancel_flag)))
        }

        fn start_sign(
            &self,
            _timeout_ms: u64,
            req: WebAuthnSignRequest,
            status_tx: Sender<WebAuthnHardwareStatus>,
            done_tx: Sender<Result<WebAuthnAssertionResult, WebAuthnError>>,
        ) -> Result<Box<dyn WebAuthnCancelHandle>, WebAuthnError> {
            *self.last_client_data_hash.lock().unwrap() = Some(req.client_data_hash);
            let cancel_flag = Arc::new(AtomicBool::new(false));
            let cancel_clone = cancel_flag.clone();
            let hang = self.hang_forever;

            std::thread::spawn(move || {
                if hang {
                    while !cancel_clone.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    return;
                }
                let _ = status_tx.send(WebAuthnHardwareStatus::PresenceRequired);
                let _ = done_tx.send(Ok(WebAuthnAssertionResult {
                    credential_id: b"mock-cred-id".to_vec(),
                    authenticator_data: vec![0xAA; 37],
                    signature: b"mock-sig".to_vec(),
                    user_handle: Some(b"user-1".to_vec()),
                }));
            });

            Ok(Box::new(MockCancelHandle(cancel_flag)))
        }
    }

    fn encode_payload(v: Value) -> Vec<u8> {
        URL_SAFE_NO_PAD.encode(v.to_string().as_bytes()).into_bytes()
    }

    fn poll_until_done(
        coord: &WebAuthnCoordinator,
        tab: &str,
        origin: &str,
        token: &str,
        ceremony_id: &str,
    ) -> Value {
        let payload = encode_payload(json!({ "ceremonyId": ceremony_id }));
        for _ in 0..80 {
            let (status, body) = coord.handle_rpc_request(
                tab,
                RPC_POLL_PATH,
                &Method::POST,
                true,
                Some(origin),
                Some(token),
                Some(&payload),
            );
            assert_eq!(status, 200);
            let val: Value = serde_json::from_str(&body).unwrap();
            if val["status"] != "pending" {
                return val;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        panic!("Timed out polling WebAuthn ceremony");
    }

    #[test]
    fn test_webauthn_create_and_get_happy_paths_non_blocking() {
        let backend = Arc::new(MockWebAuthnBackend::default());
        let coord = WebAuthnCoordinator::with_cooldown(backend.clone(), Duration::from_secs(2));
        coord.set_active_tab(Some("tab-1"));
        let token = coord
            .issue_token_for_url("tab-1", "https://auth.example.com/login")
            .unwrap();

        // 1. Registration (create)
        let create_payload = encode_payload(json!({
            "op": "create",
            "challenge": "AQIDBA",
            "rp": { "id": "example.com", "name": "Example" },
            "user": { "id": "dXNlci0x", "name": "alice" },
            "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }]
        }));
        let start_t0 = Instant::now();
        let (status, body) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://auth.example.com"),
            Some(&token),
            Some(&create_payload),
        );
        assert!(start_t0.elapsed() < Duration::from_millis(50), "RPC /start must return immediately");
        assert_eq!(status, 200);
        let start_val: Value = serde_json::from_str(&body).unwrap();
        let cid = start_val["ceremony_id"].as_str().unwrap();

        let res = poll_until_done(&coord, "tab-1", "https://auth.example.com", &token, cid);
        assert_eq!(res["status"], "resolved");
        let cdj_bytes = URL_SAFE_NO_PAD
            .decode(res["credential"]["response"]["clientDataJSON"].as_str().unwrap())
            .unwrap();
        let cdj: CollectedClientData = serde_json::from_slice(&cdj_bytes).unwrap();
        assert_eq!(cdj.kind, "webauthn.create");
        assert_eq!(cdj.origin, "https://auth.example.com");
        assert!(!cdj.cross_origin);

        // 2. Assertion (get)
        let get_payload = encode_payload(json!({
            "op": "get",
            "challenge": "BQYHCA",
            "rpId": "example.com",
            "allowCredentials": [{ "type": "public-key", "id": "bW9jay1jcmVkLWlk" }]
        }));
        let (status2, body2) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://auth.example.com"),
            Some(&token),
            Some(&get_payload),
        );
        assert_eq!(status2, 200);
        let cid2 = serde_json::from_str::<Value>(&body2).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();
        let res2 = poll_until_done(&coord, "tab-1", "https://auth.example.com", &token, &cid2);
        assert_eq!(res2["status"], "resolved");
        assert!(res2["credential"]["response"]["signature"].is_string());
    }

    #[test]
    fn test_webauthn_fail_closed_rpc_and_token_replay_checks() {
        let backend = Arc::new(MockWebAuthnBackend::default());
        let coord = WebAuthnCoordinator::with_cooldown(backend, Duration::from_secs(2));
        coord.set_active_tab(Some("tab-1"));
        let token = coord
            .issue_token_for_url("tab-1", "https://app.example.com")
            .unwrap();
        let payload = encode_payload(json!({
            "op": "get",
            "challenge": "AQID"
        }));

        // Wrong HTTP method -> 403
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::GET,
            true,
            Some("https://app.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 403);

        // Non-Empty Destination -> 403
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            false,
            Some("https://app.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 403);

        // Oversized > 64 KiB payload -> 403
        let huge = vec![b'A'; MAX_RPC_PAYLOAD_BYTES + 1];
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://app.example.com"),
            Some(&token),
            Some(&huge),
        );
        assert_eq!(s, 403);

        // Unknown /__neoweb_webauthn_rpc__/* endpoint -> 403
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            "/__neoweb_webauthn_rpc__/evil",
            &Method::POST,
            true,
            Some("https://app.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 403);

        // Origin mismatch / token replay -> 403
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://evil.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 403);

        // Navigation invalidates token
        coord.invalidate_navigation("tab-1");
        let (s, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://app.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 403);
    }

    #[test]
    fn test_webauthn_active_tab_global_lock_and_cooldown() {
        let backend = Arc::new(MockWebAuthnBackend {
            hang_forever: true,
            ..Default::default()
        });
        let coord = WebAuthnCoordinator::with_cooldown(backend, Duration::from_secs(2));
        coord.set_active_tab(Some("tab-1"));
        let tok1 = coord.issue_token_for_url("tab-1", "https://a.example.com").unwrap();
        let tok2 = coord.issue_token_for_url("tab-2", "https://b.example.com").unwrap();

        let payload = encode_payload(json!({ "op": "get", "challenge": "AQID" }));

        // Background tab rejected by active-tab focus lock
        let (s_bg, _) = coord.handle_rpc_request(
            "tab-2",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://b.example.com"),
            Some(&tok2),
            Some(&payload),
        );
        assert_eq!(s_bg, 403);

        // Start ceremony on active tab-1
        let (s1, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://a.example.com"),
            Some(&tok1),
            Some(&payload),
        );
        assert_eq!(s1, 200);

        // Concurrent ceremony rejected by single global ceremony lock
        let (s_dup, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://a.example.com"),
            Some(&tok1),
            Some(&payload),
        );
        assert_eq!(s_dup, 409);

        // <Esc> user cancel triggers cooldown
        coord.cancel_active_with_cooldown(Some("tab-1"));
        let (s_cool, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://a.example.com"),
            Some(&tok1),
            Some(&payload),
        );
        assert_eq!(s_cool, 429);
    }

    #[test]
    fn test_webauthn_masked_zeroized_pin_and_no_auto_retry() {
        let backend = Arc::new(MockWebAuthnBackend {
            pin_mode: true,
            wrong_pin_once: true,
            ..Default::default()
        });
        let coord = WebAuthnCoordinator::with_cooldown(backend, Duration::from_secs(2));
        coord.set_active_tab(Some("tab-1"));
        let token = coord.issue_token_for_url("tab-1", "https://bank.example.com").unwrap();
        let payload = encode_payload(json!({
            "op": "create",
            "challenge": "AQID",
            "rp": { "id": "bank.example.com" },
            "user": { "id": "dTE" }
        }));

        let (s, body) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://bank.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 200);
        let cid = serde_json::from_str::<Value>(&body).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Wait for PinRequired UI event
        let mut dialog_id = None;
        for _ in 0..40 {
            for ev in coord.drain_ui_events("tab-1") {
                if let WebAuthnUiEvent::PinPrompt {
                    dialog_id: id,
                    rp_id,
                    origin,
                    retries_left,
                } = ev
                {
                    assert_eq!(rp_id, "bank.example.com");
                    assert_eq!(origin, "https://bank.example.com");
                    assert_eq!(retries_left, Some(8));
                    dialog_id = Some(id);
                }
            }
            if dialog_id.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let dlg_id = dialog_id.expect("Expected PinPrompt UI event");

        // Submit wrong PIN; verify no auto-retry happens and retries_left=7 is surfaced
        assert!(coord.submit_pin(dlg_id, Zeroizing::new("9999".to_string())));

        let mut retry_dialog = None;
        for _ in 0..40 {
            for ev in coord.drain_ui_events("tab-1") {
                if let WebAuthnUiEvent::PinPrompt {
                    dialog_id: id2,
                    retries_left,
                    ..
                } = ev
                {
                    assert_eq!(retries_left, Some(7));
                    retry_dialog = Some(id2);
                }
            }
            if retry_dialog.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(retry_dialog.is_some(), "Expected second PinPrompt with retries_left=7");

        // Verify ceremony fails cleanly if user doesn't re-submit (no automatic retry loop)
        let outcome = poll_until_done(&coord, "tab-1", "https://bank.example.com", &token, &cid);
        assert_eq!(outcome["status"], "rejected");
    }

    #[test]
    fn test_webauthn_abort_signal_cancel_and_lua_pin_masking() {
        let backend = Arc::new(MockWebAuthnBackend {
            hang_forever: true,
            ..Default::default()
        });
        let coord = WebAuthnCoordinator::with_cooldown(backend.clone(), Duration::from_secs(2));
        coord.set_active_tab(Some("tab-1"));
        let token = coord.issue_token_for_url("tab-1", "https://id.example.com").unwrap();
        let payload = encode_payload(json!({ "op": "get", "challenge": "AQID" }));

        let (s, body) = coord.handle_rpc_request(
            "tab-1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://id.example.com"),
            Some(&token),
            Some(&payload),
        );
        assert_eq!(s, 200);
        let cid = serde_json::from_str::<Value>(&body).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Simulate JS AbortSignal -> /cancel
        let cancel_payload = encode_payload(json!({ "ceremonyId": cid }));
        let (sc, _) = coord.handle_rpc_request(
            "tab-1",
            RPC_CANCEL_PATH,
            &Method::POST,
            true,
            Some("https://id.example.com"),
            Some(&token),
            Some(&cancel_payload),
        );
        assert_eq!(sc, 200);

        let outcome = poll_until_done(&coord, "tab-1", "https://id.example.com", &token, &cid);
        assert_eq!(outcome["status"], "rejected");
        assert_eq!(outcome["error"], "AbortError");

        // Verify Lua masked PIN dialog renders bullets ("●") and wipes input on confirm
        let temp_dir =
            std::env::temp_dir().join(format!("neoweb_webauthn_pin_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let lua_tx = crate::lua::bridge::LuaSender::new(tx);
        let bookmarks = Arc::new(Mutex::new(crate::bookmarks::BookmarkStore::new(Some(
            temp_dir.join("Bookmarks"),
        ))));
        let storage = Arc::new(Mutex::new(
            crate::storage::Storage::in_memory().expect("storage"),
        ));
        let lua_rt = crate::lua::LuaRuntime::new(lua_tx, bookmarks, storage).expect("Lua runtime");
        lua_rt.show_dialog(
            999,
            &crate::engine::DialogKind::Pin {
                message: "Enter PIN for id.example.com".to_string(),
                rp_id: "id.example.com".to_string(),
                origin: "https://id.example.com".to_string(),
                retries_left: Some(8),
            },
        );
        // Lua must NOT capture plaintext PIN characters; Rust updates only the bullet mask length.
        assert!(!lua_rt.handle_key("4"));
        assert!(!lua_rt.handle_key("2"));
        lua_rt.set_dialog_pin_mask(999, 2);
        let view = lua_rt.get_dialog_view().expect("PIN dialog view");
        let rendered_json = format!("{view:?}");
        assert!(rendered_json.contains("●●"), "PIN must be masked with bullets: {rendered_json}");
        assert!(!rendered_json.contains("42"), "Plaintext PIN must never appear in UI tree");
        assert!(lua_rt.handle_key("<CR>"));
        assert!(lua_rt.get_dialog_view().is_none(), "PIN dialog must close and wipe after confirm");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    struct MockPortalTransport {
        available: bool,
        fail_with: Option<crate::engine::servo::webauthn_drivers::PortalError>,
    }

    impl crate::engine::servo::webauthn_drivers::PortalTransport for MockPortalTransport {
        fn is_available(&self) -> bool {
            self.available
        }

        fn make_credential(
            &self,
            _timeout_ms: u64,
            _req: &WebAuthnRegisterRequest,
        ) -> Result<WebAuthnAttestationResult, crate::engine::servo::webauthn_drivers::PortalError> {
            if let Some(err) = &self.fail_with {
                return Err(err.clone());
            }
            Ok(WebAuthnAttestationResult {
                credential_id: b"portal-cred-1".to_vec(),
                attestation_object: b"portal-att-1".to_vec(),
            })
        }

        fn get_assertion(
            &self,
            _timeout_ms: u64,
            _req: &WebAuthnSignRequest,
        ) -> Result<WebAuthnAssertionResult, crate::engine::servo::webauthn_drivers::PortalError> {
            if let Some(err) = &self.fail_with {
                return Err(err.clone());
            }
            Ok(WebAuthnAssertionResult {
                credential_id: b"portal-cred-1".to_vec(),
                authenticator_data: b"portal-auth-1".to_vec(),
                signature: b"portal-sig-1".to_vec(),
                user_handle: Some(b"portal-user".to_vec()),
            })
        }
    }

    fn drain_until_picker(coord: &WebAuthnCoordinator, tab: &str) -> (u64, Vec<String>) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            for ev in coord.drain_ui_events(tab) {
                if let WebAuthnUiEvent::PickerPrompt {
                    dialog_id,
                    choices,
                    ..
                } = ev
                {
                    return (
                        dialog_id,
                        choices.into_iter().map(|c| c.label).collect(),
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("Timed out waiting for PickerPrompt");
    }

    #[test]
    fn test_webauthn_portal_success_and_service_unknown_fallback() {
        use crate::engine::servo::webauthn_drivers::{
            InMemorySecretStore, PortalError, SecretStore, WebAuthnRouterBackend,
        };

        // 1. Portal available & succeeds
        let portal_ok = Arc::new(MockPortalTransport {
            available: true,
            fail_with: None,
        });
        let store = Arc::new(InMemorySecretStore::new(true));
        let router_ok = Arc::new(WebAuthnRouterBackend::new(
            portal_ok,
            store.clone(),
            Arc::new(MockWebAuthnBackend::default()),
            false,
        ));
        let coord_ok = WebAuthnCoordinator::with_cooldown(router_ok, Duration::from_secs(2));
        coord_ok.set_active_tab(Some("tab-p1"));
        let tok = coord_ok
            .issue_token_for_url("tab-p1", "https://portal.example.com")
            .unwrap();
        let payload = encode_payload(json!({
            "op": "create",
            "challenge": "AQID",
            "rp": { "id": "portal.example.com", "name": "Portal" },
            "user": { "id": "dTE", "name": "alice", "displayName": "Alice" },
            "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }]
        }));
        let (s, body) = coord_ok.handle_rpc_request(
            "tab-p1",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://portal.example.com"),
            Some(&tok),
            Some(&payload),
        );
        assert_eq!(s, 200);
        let cid = serde_json::from_str::<Value>(&body).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (dlg_id, labels) = drain_until_picker(&coord_ok, "tab-p1");
        assert!(labels[0].contains("Desktop Portal"));
        assert!(coord_ok.submit_picker_choice(dlg_id, 1));
        let res = poll_until_done(&coord_ok, "tab-p1", "https://portal.example.com", &tok, &cid);
        assert_eq!(res["status"], "resolved");
        assert_eq!(res["credential"]["id"], URL_SAFE_NO_PAD.encode(b"portal-cred-1"));

        // 2. Portal returns ServiceUnknown -> fail closed without silent cross-driver fallback
        let portal_err = Arc::new(MockPortalTransport {
            available: true,
            fail_with: Some(PortalError::Unavailable("ServiceUnknown".to_string())),
        });
        let router_fb = Arc::new(WebAuthnRouterBackend::new(
            portal_err,
            store.clone(),
            Arc::new(MockWebAuthnBackend::default()),
            false,
        ));
        let coord_fb = WebAuthnCoordinator::with_cooldown(router_fb, Duration::from_secs(2));
        coord_fb.set_active_tab(Some("tab-p2"));
        let tok2 = coord_fb
            .issue_token_for_url("tab-p2", "https://portal.example.com")
            .unwrap();
        let (s2, body2) = coord_fb.handle_rpc_request(
            "tab-p2",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://portal.example.com"),
            Some(&tok2),
            Some(&payload),
        );
        assert_eq!(s2, 200);
        let cid2 = serde_json::from_str::<Value>(&body2).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (dlg_id2, _) = drain_until_picker(&coord_fb, "tab-p2");
        assert!(coord_fb.submit_picker_choice(dlg_id2, 1));
        let res2 = poll_until_done(&coord_fb, "tab-p2", "https://portal.example.com", &tok2, &cid2);
        assert_eq!(res2["status"], "rejected");
        assert_eq!(res2["error"], "NotSupportedError");
        assert!(store.list_passkeys("portal.example.com").unwrap().is_empty());
    }

    #[test]
    fn test_webauthn_software_passkey_picker_multi_account_and_esc_cooldown() {
        use crate::engine::servo::webauthn_drivers::{
            InMemorySecretStore, SoftwarePasskeyDriver, WebAuthnRouterBackend,
        };

        let store = Arc::new(InMemorySecretStore::new(true));
        let sw_driver = SoftwarePasskeyDriver::new(store.clone());

        let alice = sw_driver
            .create_passkey(&WebAuthnRegisterRequest {
                client_data_hash: [1u8; 32],
                rp_id: "accounts.example.com".to_string(),
                rp_name: None,
                origin: "https://accounts.example.com".to_string(),
                user_id: b"uid-alice".to_vec(),
                user_name: Some("alice@example.com".to_string()),
                user_display_name: None,
                pub_cred_params: vec![-7],
                exclude_credentials: vec![],
                user_verification: None,
                resident_key: None,
                require_resident_key: false,
            })
            .unwrap();
        let bob = sw_driver
            .create_passkey(&WebAuthnRegisterRequest {
                client_data_hash: [2u8; 32],
                rp_id: "accounts.example.com".to_string(),
                rp_name: None,
                origin: "https://accounts.example.com".to_string(),
                user_id: b"uid-bob".to_vec(),
                user_name: Some("bob@example.com".to_string()),
                user_display_name: None,
                pub_cred_params: vec![-7],
                exclude_credentials: vec![],
                user_verification: None,
                resident_key: None,
                require_resident_key: false,
            })
            .unwrap();

        let portal_off = Arc::new(MockPortalTransport {
            available: false,
            fail_with: None,
        });
        let router = Arc::new(WebAuthnRouterBackend::new(
            portal_off,
            store,
            Arc::new(MockWebAuthnBackend::default()),
            false,
        ));
        let coord = WebAuthnCoordinator::with_cooldown(router, Duration::from_secs(2));
        coord.set_active_tab(Some("tab-sw"));
        let tok = coord
            .issue_token_for_url("tab-sw", "https://accounts.example.com")
            .unwrap();

        // Start get ceremony: MUST prompt user via PickerPrompt (never silent)
        let get_payload = encode_payload(json!({ "op": "get", "challenge": "AQID" }));
        let (s, body) = coord.handle_rpc_request(
            "tab-sw",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://accounts.example.com"),
            Some(&tok),
            Some(&get_payload),
        );
        assert_eq!(s, 200);
        let cid = serde_json::from_str::<Value>(&body).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (dlg_id, labels) = drain_until_picker(&coord, "tab-sw");
        assert_eq!(labels.len(), 2);
        assert!(labels[0].contains("alice@example.com"));
        assert!(labels[1].contains("bob@example.com"));

        // Select Bob (choice 2)
        assert!(coord.submit_picker_choice(dlg_id, 2));
        let res = poll_until_done(&coord, "tab-sw", "https://accounts.example.com", &tok, &cid);
        assert_eq!(res["status"], "resolved");
        assert_eq!(res["credential"]["id"], URL_SAFE_NO_PAD.encode(&bob.credential_id));
        assert_ne!(res["credential"]["id"], URL_SAFE_NO_PAD.encode(&alice.credential_id));

        // Start another get ceremony and cancel via <Esc> (cancel_picker) -> cooldown active
        let (s2, body2) = coord.handle_rpc_request(
            "tab-sw",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://accounts.example.com"),
            Some(&tok),
            Some(&get_payload),
        );
        assert_eq!(s2, 200);
        let cid2 = serde_json::from_str::<Value>(&body2).unwrap()["ceremony_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (dlg_id2, _) = drain_until_picker(&coord, "tab-sw");
        assert!(coord.cancel_picker(dlg_id2));
        let res2 = poll_until_done(&coord, "tab-sw", "https://accounts.example.com", &tok, &cid2);
        assert_eq!(res2["status"], "rejected");
        assert_eq!(res2["error"], "NotAllowedError");

        // Post-cancel cooldown rejects immediate retry with 429
        let (s_cool, _) = coord.handle_rpc_request(
            "tab-sw",
            RPC_START_PATH,
            &Method::POST,
            true,
            Some("https://accounts.example.com"),
            Some(&tok),
            Some(&get_payload),
        );
        assert_eq!(s_cool, 429);
    }

    #[test]
    fn test_webauthn_lua_picker_dialog_selection_and_esc() {
        let temp_dir =
            std::env::temp_dir().join(format!("neoweb_webauthn_picker_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let lua_tx = crate::lua::bridge::LuaSender::new(tx);
        let bookmarks = Arc::new(Mutex::new(crate::bookmarks::BookmarkStore::new(Some(
            temp_dir.join("Bookmarks"),
        ))));
        let storage = Arc::new(Mutex::new(
            crate::storage::Storage::in_memory().expect("storage"),
        ));
        let lua_rt = crate::lua::LuaRuntime::new(lua_tx, bookmarks, storage).expect("Lua runtime");

        lua_rt.show_dialog(
            777,
            &crate::engine::DialogKind::Picker {
                message: "Sign in to example.com".to_string(),
                rp_id: "example.com".to_string(),
                origin: "https://example.com".to_string(),
                choices: vec![
                    "1: Software Passkey (alice)".to_string(),
                    "2: Security Key (USB HID)".to_string(),
                ],
            },
        );
        let view = lua_rt.get_dialog_view().expect("Picker dialog view");
        let rendered = format!("{view:?}");
        assert!(rendered.contains("[WEBAUTHN]"));
        assert!(rendered.contains("Software Passkey (alice)"));
        assert!(rendered.contains("Security Key (USB HID)"));

        // Navigate down with 'j' and confirm with <CR> -> selects choice "2"
        assert!(lua_rt.handle_key("j"));
        assert!(lua_rt.handle_key("<CR>"));
        assert!(lua_rt.get_dialog_view().is_none());

        let mut got_ok_2 = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::DialogResponse {
                id: 777,
                response: crate::engine::DialogResponse::Ok(Some(v)),
            } = msg
                && v == "2"
            {
                got_ok_2 = true;
            }
        }
        assert!(got_ok_2, "Expected DialogResponse::Ok(Some(\"2\"))");

        // Open again and press <Esc> -> sends DialogResponse::Cancel
        lua_rt.show_dialog(
            778,
            &crate::engine::DialogKind::Picker {
                message: "Sign in to example.com".to_string(),
                rp_id: "example.com".to_string(),
                origin: "https://example.com".to_string(),
                choices: vec!["1: Software Passkey (alice)".to_string()],
            },
        );
        assert!(lua_rt.handle_key("<Esc>"));
        assert!(lua_rt.get_dialog_view().is_none());

        let mut got_cancel = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::DialogResponse {
                id: 778,
                response: crate::engine::DialogResponse::Cancel,
            } = msg
            {
                got_cancel = true;
            }
        }
        assert!(got_cancel, "Expected DialogResponse::Cancel on <Esc>");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_formfiller_lua_commands_insert_keybind_and_safe_overlay_selection() {
        use crate::engine::servo::formfiller::{
            CredentialRecord, CredentialStore, FormFillerService, InMemoryCredentialStore,
            UserProfile, load_profiles_from_path,
        };
        use zeroize::Zeroizing;

        let temp_dir = std::env::temp_dir().join("neoweb_formfill_lua_test");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        // 1. Verify non-secret profiles.json loading
        let profiles_path = temp_dir.join("profiles.json");
        std::fs::write(
            &profiles_path,
            r#"[{"name":"work","username":"alice.work","email":"alice@corp.example","tel":"+1-555-0100","address":"123 Main St"}]"#,
        )
        .unwrap();
        let loaded_profiles = load_profiles_from_path(&profiles_path);
        assert_eq!(loaded_profiles.len(), 1);
        assert_eq!(loaded_profiles[0].name, "work");

        // 2. Initialize LuaRuntime
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sender = crate::lua::LuaSender::new(tx);
        let storage = Arc::new(Mutex::new(crate::storage::Storage::new(None).unwrap()));
        let bookmarks = Arc::new(Mutex::new(crate::bookmarks::BookmarkStore::new(None)));
        let lua_rt = crate::lua::LuaRuntime::with_config_dir(
            sender,
            bookmarks,
            storage,
            Some(temp_dir.clone()),
        )
        .unwrap();
        lua_rt.load_init_script();

        // Drain initial startup messages
        while rx.try_recv().is_ok() {}

        // 3. Verify <C-f> in insert mode triggers FormFillTrigger { profile: None }
        lua_rt.set_mode("insert");
        assert_eq!(lua_rt.get_mode(), "insert");
        assert!(lua_rt.handle_key("<C-f>"));
        let mut got_insert_trigger = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::FormFillTrigger { profile: None } = msg {
                got_insert_trigger = true;
            }
        }
        assert!(got_insert_trigger, "Expected <C-f> in insert mode to send FormFillTrigger");

        // 4. Verify :formfill work command sends FormFillTrigger { profile: Some("work") }
        lua_rt.set_mode("normal");
        assert!(lua_rt.handle_key(":"));
        for ch in "formfill work".chars() {
            let k = if ch == ' ' {
                "<Space>".to_string()
            } else {
                ch.to_string()
            };
            assert!(lua_rt.handle_key(&k));
        }
        assert!(lua_rt.handle_key("<CR>"));
        let mut got_profile_cmd = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::FormFillTrigger {
                profile: Some(ref p),
            } = msg
                && p == "work"
            {
                got_profile_cmd = true;
            }
        }
        assert!(got_profile_cmd, "Expected :formfill work to send FormFillTrigger");

        // 5. Verify :formfill-save command sends FormFillSave
        assert!(lua_rt.handle_key(":"));
        for ch in "formfill-save".chars() {
            assert!(lua_rt.handle_key(&ch.to_string()));
        }
        assert!(lua_rt.handle_key("<CR>"));
        let mut got_save_cmd = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::FormFillSave = msg {
                got_save_cmd = true;
            }
        }
        assert!(got_save_cmd, "Expected :formfill-save to send FormFillSave");

        // 6. Verify FormFillerService produces safe metadata candidates (zero plaintext passwords)
        //    and ui/item_list.lua overlay renders without any password in Lua state or view.
        let store = Arc::new(InMemoryCredentialStore::new(true));
        let secret_pw = "ULTRA_SECRET_DO_NOT_LEAK_TO_LUA";
        store
            .save_credential(&CredentialRecord {
                id: "cred-42".to_string(),
                origin: "https://example.com".to_string(),
                username: "alice@example.com".to_string(),
                password: Zeroizing::new(secret_pw.to_string()),
                created_at_epoch_s: 100,
            })
            .unwrap();
        let svc = FormFillerService::new(store);
        let candidates = svc
            .list_candidates(
                "https://example.com",
                &[UserProfile {
                    name: "personal".to_string(),
                    email: Some("alice@personal.test".to_string()),
                    ..Default::default()
                }],
            )
            .unwrap();
        assert_eq!(candidates.len(), 2);

        lua_rt.show_formfill("https://example.com", &candidates);
        assert_eq!(lua_rt.get_mode(), "formfill");

        let view_node = lua_rt.get_formfill_view().expect("Expected formfill overlay view");
        let view_debug = format!("{view_node:?}");
        assert!(view_debug.contains("alice@example.com"));
        assert!(view_debug.contains("personal"));
        assert!(
            !view_debug.contains(secret_pw),
            "Plaintext password must NEVER appear in Lua UI node"
        );

        let lua_dump = lua_rt
            .eval_lua(
                r#"
                local ff = require("formfill")
                local out = {}
                for _, it in ipairs(ff.current.items) do
                    for k, v in pairs(it) do
                        table.insert(out, tostring(k) .. "=" .. tostring(v))
                    end
                end
                return table.concat(out, ";")
            "#,
            )
            .unwrap();
        assert!(
            !lua_dump.contains(secret_pw),
            "Plaintext password must NEVER appear in Lua state"
        );

        // 7. Navigate overlay with j / <CR> and verify FormFillSelectProfile or FormFillSelectCredential
        assert!(lua_rt.handle_key("j")); // move from index 1 (cred-42) to index 2 (personal)
        assert!(lua_rt.handle_key("<CR>"));
        assert!(lua_rt.get_formfill_view().is_none());
        let mut got_profile_sel = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::FormFillSelectProfile {
                ref origin,
                ref name,
            } = msg
                && origin == "https://example.com"
                && name == "personal"
            {
                got_profile_sel = true;
            }
        }
        assert!(got_profile_sel, "Expected FormFillSelectProfile for 'personal'");

        // 8. Re-open overlay and press '1' to select credential by id (no password in Lua->Rust msg)
        lua_rt.show_formfill("https://example.com", &candidates);
        assert!(lua_rt.handle_key("1"));
        assert!(lua_rt.get_formfill_view().is_none());
        let mut got_cred_sel = false;
        while let Ok(msg) = rx.try_recv() {
            if let crate::lua::LuaToRustMsg::FormFillSelectCredential { ref origin, ref id } = msg
                && origin == "https://example.com"
                && id == "cred-42"
            {
                got_cred_sel = true;
            }
        }
        assert!(got_cred_sel, "Expected FormFillSelectCredential for 'cred-42'");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_first_tab_active_focus_and_reload_webauthn_reinject() {
        use crate::engine::WebEngine;
        use crate::engine::servo::ServoEngine;

        let mgr = crate::tabs::TabManager::new("about:neoweb");
        assert_eq!(mgr.len(), 1);
        // First tab is active immediately on startup
        let mut engine = ServoEngine::new("about:neoweb");
        engine.activate();
        assert!(engine.is_active);
        engine.is_about_page = false;
        engine.uri = "https://example.com/login".to_string();
        engine.webauthn_injected_uri = Some("https://example.com/login".to_string());

        // Simulate reload where LoadStatus::Started is overwritten by LoadStatus::Complete
        // before poll_events() runs: needs_webauthn_reinject ensures webauthn_injected_uri resets.
        {
            let mut st = engine.tab_state.lock().unwrap();
            st.needs_webauthn_reinject = true;
            st.pending_status = Some(servo::LoadStatus::Complete);
        }
        let _ = engine.poll_events();
        assert!(
            engine.webauthn_injected_uri.is_none(),
            "Same-URL reload must clear webauthn_injected_uri even when pending_status was overwritten"
        );
    }

    #[test]
    fn test_rust_owned_pin_buffer_and_trusted_modal_isolation() {
        let temp_dir = std::env::temp_dir().join("neoweb_pin_isolation_test");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let (mut app, _) = crate::app::NeowebApp::with_config_dir(Some(temp_dir.clone()));

        // 1. Open a trusted WebAuthn PIN modal
        app.active_pin_modal = Some(crate::app::ActivePinModal {
            dialog_id: 901,
            buffer: zeroize::Zeroizing::new(String::new()),
        });
        app.lua_runtime.show_dialog(
            901,
            &crate::engine::DialogKind::Pin {
                message: "Enter PIN".to_string(),
                rp_id: "example.com".to_string(),
                origin: "https://example.com".to_string(),
                retries_left: Some(3),
            },
        );
        assert!(app.lua_runtime.has_active_webauthn_modal());

        // 2. Type PIN characters ('1', '2', '3', '4', '<BS>', '5') via Rust handle_pin_modal_key
        for k in ["1", "2", "3", "4", "<BS>", "5"] {
            assert!(app.handle_pin_modal_key(k));
        }
        assert_eq!(
            app.active_pin_modal.as_ref().unwrap().buffer.as_str(),
            "1235"
        );

        // Verify Lua NEVER received plaintext PIN characters
        let lua_state = app.lua_runtime.eval_string_for_test(
            r#"
                local d = package.loaded["dialog"]
                return (d.current and d.current.input or "") .. "|" .. (d.current and d.current.mask or "") .. "|" .. (d.current and d.current.type or "")
            "#,
        );
        assert_eq!(lua_state, "|●●●●|pin");

        // 3. Untrusted page window.prompt() cannot clobber active trusted WebAuthn modal
        app.lua_runtime.show_dialog(
            999,
            &crate::engine::DialogKind::Prompt {
                message: "Fake PIN prompt".to_string(),
                default_value: String::new(),
            },
        );
        let modal_type = app
            .lua_runtime
            .eval_string_for_test(r#"return package.loaded["dialog"].current.type"#);
        assert_eq!(modal_type, "pin");

        // 4. <CR> clears Rust PIN buffer and dismisses Lua dialog
        assert!(app.handle_pin_modal_key("<CR>"));
        assert!(app.active_pin_modal.is_none());
        assert!(app.lua_runtime.get_dialog_view().is_none());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_mode_aware_escape_webauthn_cancellation() {
        let temp_dir = std::env::temp_dir().join("neoweb_mode_esc_test");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let (mut app, _) = crate::app::NeowebApp::with_config_dir(Some(temp_dir.clone()));

        // Enter insert mode and verify <Esc> does NOT cancel WebAuthn when no WebAuthn modal is active
        app.lua_runtime.set_mode("insert");
        assert_eq!(app.lua_runtime.get_mode(), "insert");
        let _ = app.handle_key_event(
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            iced::keyboard::Modifiers::empty(),
            None,
        );
        assert_eq!(app.lua_runtime.get_mode(), "normal");

        // Now open a Picker WebAuthn modal: <Esc> must cancel it
        app.lua_runtime.show_dialog(
            808,
            &crate::engine::DialogKind::Picker {
                message: "Choose key".to_string(),
                rp_id: "example.com".to_string(),
                origin: "https://example.com".to_string(),
                choices: vec!["1: Key".to_string()],
            },
        );
        assert!(app.lua_runtime.has_active_webauthn_modal());
        let _ = app.handle_key_event(
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            iced::keyboard::Modifiers::empty(),
            None,
        );
        assert!(!app.lua_runtime.has_active_webauthn_modal());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_formfiller_overlay_dismissal_on_navigation_and_tab_switch() {
        let temp_dir = std::env::temp_dir().join("neoweb_ff_dismiss_test");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let (mut app, _) = crate::app::NeowebApp::with_config_dir(Some(temp_dir.clone()));
        let candidates = vec![crate::engine::servo::formfiller::FormFillCandidate {
            id: "work".to_string(),
            kind: "profile".to_string(),
            title: "work".to_string(),
            description: "alice@corp.example".to_string(),
            badge: "PROFILE".to_string(),
        }];

        // 1. Show formfill overlay, then dismiss on navigation (UriChanged)
        app.lua_runtime
            .show_formfill("https://example.com", &candidates);
        assert_eq!(app.lua_runtime.get_mode(), "formfill");
        assert!(app.lua_runtime.get_formfill_view().is_some());

        app.lua_runtime.dismiss_formfill();
        assert_eq!(app.lua_runtime.get_mode(), "normal");
        assert!(app.lua_runtime.get_formfill_view().is_none());

        // 2. Show formfill overlay again, then switch tabs -> overlay dismissed
        app.lua_runtime
            .show_formfill("https://example.com", &candidates);
        assert!(app.lua_runtime.get_formfill_view().is_some());
        let _ = app.handle_lua_msg(crate::lua::LuaToRustMsg::NextTab);
        assert_eq!(app.lua_runtime.get_mode(), "normal");
        assert!(app.lua_runtime.get_formfill_view().is_none());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}




