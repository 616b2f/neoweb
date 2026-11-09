//! Link hinting scripts, prefix-free key generation, and JSON schemas for follow mode.

pub const DEFAULT_HINT_ALPHABET: &str = "asdfghjklqwertyuiopzxcvbnm";

pub const HINT_KEYS: &[&str] = &[
    "a", "s", "d", "f", "g", "h", "j", "k", "l", "q", "w", "e", "r", "t", "y", "u", "i", "o", "p",
    "z", "x", "c", "v", "b", "n", "m", "1", "2", "3", "4", "5", "6", "7", "8", "9",
];

#[derive(Debug, serde::Deserialize)]
pub struct HintJson {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub uri: String,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
}

/// Generates strictly prefix-free hint keys for the given count using the default alphabet.
///
/// If `count <= 26`, uniform 1-character keys ("a".."m") are generated.
/// If `26 < count <= 676`, uniform 2-character keys ("aa".."mm") are generated.
/// If `count > 676`, uniform 3-character keys ("aaa".."mmm") are generated.
/// Because all keys in a batch have identical uniform length, no key can be a prefix of another.
pub fn generate_hint_keys(count: usize) -> Vec<String> {
    generate_hint_keys_with_alphabet(count, DEFAULT_HINT_ALPHABET)
}

/// Generates strictly prefix-free hint keys using a custom alphabet.
pub fn generate_hint_keys_with_alphabet(count: usize, alphabet: &str) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let chars: Vec<char> = alphabet.chars().collect();
    let base = chars.len();
    if base == 0 {
        return Vec::new();
    }

    if count <= base {
        return (0..count).map(|i| chars[i].to_string()).collect();
    }

    if count <= base * base {
        return (0..count)
            .map(|i| {
                let first = chars[i / base];
                let second = chars[i % base];
                format!("{}{}", first, second)
            })
            .collect();
    }

    (0..count)
        .map(|i| {
            let first = chars[i / (base * base)];
            let second = chars[(i / base) % base];
            let third = chars[i % base];
            format!("{}{}{}", first, second, third)
        })
        .collect()
}

/// Checks whether a collection of keys is strictly prefix-free (no key is a proper prefix of any other).
pub fn is_prefix_free(keys: &[String]) -> bool {
    for (i, k1) in keys.iter().enumerate() {
        for (j, k2) in keys.iter().enumerate() {
            if i != j && k2.starts_with(k1) {
                return false;
            }
        }
    }
    true
}

/// Generates a JavaScript snippet to dynamically filter and highlight overlay badges in the DOM.
///
/// Matching badges remain full opacity (`1.0`) with the matched prefix highlighted.
/// Non-matching badges are dimmed (`opacity: 0.15`).
/// If `query` is empty, all badges are restored to full opacity with plain text.
pub fn generate_hint_filter_script(query: &str) -> String {
    let query_escaped = query
        .to_ascii_lowercase()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    format!(
        r#"
        (function() {{
            var query = '{query_escaped}'.toLowerCase();
            var badges = document.querySelectorAll('.__neoweb_hint_badge');
            for (var i = 0; i < badges.length; i++) {{
                var b = badges[i];
                var k = (b.getAttribute('data-hint-key') || '').toLowerCase();
                if (!query || k.indexOf(query) === 0) {{
                    b.style.opacity = '1.0';
                    if (query.length > 0 && k.indexOf(query) === 0) {{
                        var matchPart = k.substring(0, query.length);
                        var restPart = k.substring(query.length);
                        b.innerHTML = '<span style="color: #f7768e; text-decoration: underline;">' + matchPart + '</span>' + restPart;
                    }} else {{
                        b.innerText = b.getAttribute('data-hint-key') || '';
                    }}
                }} else {{
                    b.style.opacity = '0.15';
                    b.innerText = b.getAttribute('data-hint-key') || '';
                }}
            }}
        }})()
        "#
    )
}

pub const HINT_EXTRACTION_SCRIPT: &str = r#"
(function() {
    var old = document.getElementById('__neoweb_hints_overlay');
    if (old) old.remove();

    var candidates = document.querySelectorAll('a[href], button, input:not([type=hidden]), textarea, select, [role=button], [role=link], [onclick]');
    var alphabet = 'asdfghjklqwertyuiopzxcvbnm';
    var visible = [];

    for (var i = 0; i < candidates.length; i++) {
        var el = candidates[i];
        var rect = el.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0 && rect.bottom > 0 && rect.top < window.innerHeight && rect.right > 0 && rect.left < window.innerWidth) {
            var style = window.getComputedStyle(el);
            if (style.visibility !== 'hidden' && style.display !== 'none' && style.opacity !== '0') {
                visible.push({ el: el, rect: rect });
                if (visible.length >= 676) break;
            }
        }
    }

    var count = visible.length;
    var base = alphabet.length;
    var hints = [];

    var overlay = document.createElement('div');
    overlay.id = '__neoweb_hints_overlay';
    overlay.style.position = 'fixed';
    overlay.style.top = '0';
    overlay.style.left = '0';
    overlay.style.width = '100vw';
    overlay.style.height = '100vh';
    overlay.style.pointerEvents = 'none';
    overlay.style.zIndex = '2147483647';

    for (var i = 0; i < count; i++) {
        var item = visible[i];
        var el = item.el;
        var rect = item.rect;
        var key;
        if (count <= base) {
            key = alphabet[i];
        } else if (count <= base * base) {
            var first = alphabet[Math.floor(i / base)];
            var second = alphabet[i % base];
            key = first + second;
        } else {
            var first = alphabet[Math.floor(i / (base * base))];
            var second = alphabet[Math.floor(i / base) % base];
            var third = alphabet[i % base];
            key = first + second + third;
        }

        var href = el.href || el.getAttribute('href') || '';
        var label = (el.innerText || el.value || el.title || el.getAttribute('aria-label') || el.tagName).trim();
        if (label.length > 50) label = label.substring(0, 47) + '...';

        el.setAttribute('data-neoweb-hint', key);

        var badge = document.createElement('span');
        badge.className = '__neoweb_hint_badge';
        badge.setAttribute('data-hint-key', key);
        badge.innerText = key;
        badge.style.position = 'absolute';
        badge.style.left = Math.max(0, rect.left) + 'px';
        badge.style.top = Math.max(0, rect.top) + 'px';
        badge.style.background = '#e0af68';
        badge.style.color = '#1a1b26';
        badge.style.fontFamily = 'monospace';
        badge.style.fontSize = '12px';
        badge.style.fontWeight = 'bold';
        badge.style.padding = '1px 4px';
        badge.style.borderRadius = '3px';
        badge.style.border = '1px solid #1a1b26';
        badge.style.boxShadow = '0 2px 4px rgba(0,0,0,0.5)';
        badge.style.lineHeight = '14px';
        overlay.appendChild(badge);

        hints.push({
            key: key,
            label: label,
            uri: href,
            x: rect.left,
            y: rect.top,
            width: rect.width,
            height: rect.height
        });
    }

    if (document.body) {
        document.body.appendChild(overlay);
    }
    return JSON.stringify(hints);
})()
"#;

pub const HINT_CLEANUP_SCRIPT: &str = r#"
(function() {
    var old = document.getElementById('__neoweb_hints_overlay');
    if (old) old.remove();
    var tagged = document.querySelectorAll('[data-neoweb-hint]');
    for (var i = 0; i < tagged.length; i++) {
        tagged[i].removeAttribute('data-neoweb-hint');
    }
})()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prefix_free_hint_generation_counts() {
        assert!(generate_hint_keys(0).is_empty());

        // Count <= 26: 1-character uniform
        for count in 1..=26 {
            let keys = generate_hint_keys(count);
            assert_eq!(keys.len(), count);
            assert!(
                keys.iter().all(|k| k.len() == 1),
                "All keys for count <= 26 must have length 1"
            );
            assert!(
                is_prefix_free(&keys),
                "Keys for count {} must be strictly prefix-free",
                count
            );
        }

        // Count > 26 (e.g. 27, 50, 100, 676): 2-character uniform
        for &count in &[27, 50, 100, 250, 676] {
            let keys = generate_hint_keys(count);
            assert_eq!(keys.len(), count);
            assert!(
                keys.iter().all(|k| k.len() == 2),
                "All keys for count {} must have length 2",
                count
            );
            assert!(
                is_prefix_free(&keys),
                "Keys for count {} must be strictly prefix-free",
                count
            );
        }

        // Count > 676: 3-character uniform
        let large_keys = generate_hint_keys(700);
        assert_eq!(large_keys.len(), 700);
        assert!(
            large_keys.iter().all(|k| k.len() == 3),
            "All keys for count > 676 must have length 3"
        );
        assert!(is_prefix_free(&large_keys));
    }

    #[test]
    fn test_hint_filter_script_generation() {
        let script_empty = generate_hint_filter_script("");
        assert!(script_empty.contains("var query = ''.toLowerCase();"));
        assert!(script_empty.contains("b.style.opacity = '1.0'"));

        let script_query = generate_hint_filter_script("ab");
        assert!(script_query.contains("var query = 'ab'.toLowerCase();"));
        assert!(script_query.contains("b.style.opacity = '0.15'"));
        assert!(script_query.contains("matchPart"));
    }
}
