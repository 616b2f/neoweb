//! Compatibility polyfills and shims for modern Web APIs and component frameworks.
//!
//! Evaluated early in every web context before document scripts run to ensure
//! modern Single Page Applications (SPAs) and component frameworks (e.g. GitHub React views)
//! execute without aborting due to missing or partially implemented browser APIs.

use servo::UserScript;
use std::rc::Rc;

/// Early-injected polyfill script injected into all web documents.
pub const COMPAT_POLYFILL_SCRIPT: &str = r#"
(function() {
  'use strict';

  // 1. requestIdleCallback / cancelIdleCallback shim
  if (typeof window !== 'undefined') {
    if (!window.requestIdleCallback) {
      window.requestIdleCallback = function(cb, options) {
        var start = Date.now();
        var timeout = (options && options.timeout) || 50;
        return window.setTimeout(function() {
          cb({
            didTimeout: false,
            timeRemaining: function() {
              return Math.max(0, 50 - (Date.now() - start));
            }
          });
        }, 1);
      };
    }
    if (!window.cancelIdleCallback) {
      window.cancelIdleCallback = function(id) {
        window.clearTimeout(id);
      };
    }
  }

  // 2. navigator.userAgentData (Client Hints API)
  if (typeof navigator !== 'undefined' && !navigator.userAgentData) {
    var brands = [
      { brand: 'Chromium', version: '130' },
      { brand: 'Not?A_Brand', version: '24' },
      { brand: 'Neoweb', version: '1' }
    ];
    var userAgentData = {
      brands: brands,
      mobile: false,
      platform: 'Linux',
      getHighEntropyValues: function(hints) {
        return Promise.resolve({
          brands: brands,
          mobile: false,
          platform: 'Linux',
          platformVersion: '6.0.0',
          architecture: 'x86',
          bitness: '64',
          model: '',
          uaFullVersion: '130.0.0.0',
          fullVersionList: brands
        });
      },
      toJSON: function() {
        return {
          brands: brands,
          mobile: false,
          platform: 'Linux'
        };
      }
    };
    try {
      Object.defineProperty(navigator, 'userAgentData', {
        value: userAgentData,
        configurable: true,
        enumerable: true,
        writable: false
      });
    } catch (_) {
      navigator.userAgentData = userAgentData;
    }
  }

  // 3. window.structuredClone fallback
  if (typeof window !== 'undefined' && typeof window.structuredClone !== 'function') {
    window.structuredClone = function(value) {
      if (value === undefined) return undefined;
      function clone(obj, hash) {
        if (Object(obj) !== obj) return obj;
        if (hash.has(obj)) return hash.get(obj);
        if (obj instanceof Date) return new Date(obj.getTime());
        if (obj instanceof RegExp) return new RegExp(obj.source, obj.flags);
        if (typeof Map !== 'undefined' && obj instanceof Map) {
          var mapCopy = new Map();
          hash.set(obj, mapCopy);
          obj.forEach(function(v, k) { mapCopy.set(k, clone(v, hash)); });
          return mapCopy;
        }
        if (typeof Set !== 'undefined' && obj instanceof Set) {
          var setCopy = new Set();
          hash.set(obj, setCopy);
          obj.forEach(function(v) { setCopy.add(clone(v, hash)); });
          return setCopy;
        }
        if (typeof ArrayBuffer !== 'undefined' && obj instanceof ArrayBuffer) {
          return obj.slice(0);
        }
        if (typeof ArrayBuffer !== 'undefined' && ArrayBuffer.isView(obj)) {
          return new obj.constructor(obj.buffer.slice(0), obj.byteOffset, obj.length);
        }
        var result = Array.isArray(obj) ? [] : Object.create(Object.getPrototypeOf(obj) || Object.prototype);
        hash.set(obj, result);
        var keys = Object.keys(obj);
        for (var i = 0; i < keys.length; i++) {
          var k = keys[i];
          result[k] = clone(obj[k], hash);
        }
        return result;
      }
      try {
        var hash = typeof WeakMap !== 'undefined' ? new WeakMap() : {
          has: function() { return false; },
          set: function() {},
          get: function() { return undefined; }
        };
        return clone(value, hash);
      } catch (_) {
        return JSON.parse(JSON.stringify(value));
      }
    };
  }

  // 4. Element.prototype.scrollIntoView / scrollTo / scrollBy options dictionary handling
  if (typeof Element !== 'undefined' && Element.prototype) {
    var origScrollIntoView = Element.prototype.scrollIntoView;
    if (typeof origScrollIntoView === 'function') {
      Element.prototype.scrollIntoView = function(arg) {
        try {
          if (typeof arg === 'object' && arg !== null) {
            var alignWithTop = arg.block !== 'end';
            return origScrollIntoView.call(this, alignWithTop);
          }
          return origScrollIntoView.apply(this, arguments);
        } catch (_) {
          // Graceful fallback ignoring unsupported scroll options dictionary
        }
      };
    } else {
      Element.prototype.scrollIntoView = function() {};
    }
  }

  if (typeof window !== 'undefined') {
    ['scrollTo', 'scrollBy'].forEach(function(method) {
      if (typeof window[method] === 'function') {
        var orig = window[method];
        window[method] = function(arg1, arg2) {
          try {
            if (typeof arg1 === 'object' && arg1 !== null) {
              var x = typeof arg1.left === 'number' ? arg1.left : (window.scrollX || 0);
              var y = typeof arg1.top === 'number' ? arg1.top : (window.scrollY || 0);
              return orig.call(window, x, y);
            }
            return orig.apply(window, arguments);
          } catch (_) {
            // Graceful fallback
          }
        };
      }
    });
  }

  // 5. window.matchMedia addEventListener('change', ...) / removeEventListener compatibility
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    var origMatchMedia = window.matchMedia;
    window.matchMedia = function(query) {
      var mql = origMatchMedia.call(window, query);
      if (mql) {
        if (!mql.addEventListener) {
          mql.addEventListener = function(type, listener) {
            if (type === 'change' && typeof mql.addListener === 'function') {
              mql.addListener(listener);
            }
          };
        }
        if (!mql.removeEventListener) {
          mql.removeEventListener = function(type, listener) {
            if (type === 'change' && typeof mql.removeListener === 'function') {
              mql.removeListener(listener);
            }
          };
        }
      }
      return mql;
    };
  }
  if (typeof MediaQueryList !== 'undefined' && MediaQueryList.prototype) {
    if (!MediaQueryList.prototype.addEventListener && typeof MediaQueryList.prototype.addListener === 'function') {
      MediaQueryList.prototype.addEventListener = function(type, listener) {
        if (type === 'change') {
          this.addListener(listener);
        }
      };
    }
    if (!MediaQueryList.prototype.removeEventListener && typeof MediaQueryList.prototype.removeListener === 'function') {
      MediaQueryList.prototype.removeEventListener = function(type, listener) {
        if (type === 'change') {
          this.removeListener(listener);
        }
      };
    }
  }

  // 6. CSSStyleSheet replaceSync / replace safety stub if missing
  if (typeof CSSStyleSheet !== 'undefined' && CSSStyleSheet.prototype) {
    if (typeof CSSStyleSheet.prototype.replaceSync !== 'function') {
      CSSStyleSheet.prototype.replaceSync = function(text) {
        return text;
      };
    }
    if (typeof CSSStyleSheet.prototype.replace !== 'function') {
      CSSStyleSheet.prototype.replace = function(text) {
        return Promise.resolve(this.replaceSync ? this.replaceSync(text) : text);
      };
    }
  }

  // 7. Observers safety fallback stubs
  if (typeof window !== 'undefined') {
    if (typeof window.ReportingObserver === 'undefined') {
      window.ReportingObserver = function() {
        return {
          observe: function() {},
          disconnect: function() {},
          takeRecords: function() { return []; }
        };
      };
    }
    if (typeof window.IntersectionObserver === 'undefined') {
      window.IntersectionObserver = function() {
        return {
          observe: function() {},
          unobserve: function() {},
          disconnect: function() {},
          takeRecords: function() { return []; }
        };
      };
    }
    if (typeof window.ResizeObserver === 'undefined') {
      window.ResizeObserver = function() {
        return {
          observe: function() {},
          unobserve: function() {},
          disconnect: function() {}
        };
      };
    }
  }
})();
"#;

/// Returns an `Rc<UserScript>` containing the default compatibility polyfills.
pub fn default_compat_user_script() -> Rc<UserScript> {
    Rc::new(UserScript::new(COMPAT_POLYFILL_SCRIPT.to_string(), None))
}

/// Alias for `default_compat_user_script`.
pub fn default_compat_script() -> Rc<UserScript> {
    default_compat_user_script()
}
