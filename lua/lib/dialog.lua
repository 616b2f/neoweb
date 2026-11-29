-- lua/lib/dialog.lua
-- JavaScript simple dialog delegation for Neoweb (alert, confirm, prompt)

local ui_dialog = require("ui.dialog")

local _M = {}

_M.current = nil

--- Returns true when a trusted WebAuthn security modal (PIN or Picker) is active
function _M.has_active_webauthn_modal()
    return _M.current ~= nil and (_M.current.type == "pin" or _M.current.type == "picker")
end

--- Show a JavaScript dialog request
function _M.show(w, id, dtype, message, default_val, choices)
    w = w or _G.w
    dtype = dtype or "alert"
    -- Trusted WebAuthn modals cannot be clobbered by untrusted page SimpleDialogs
    if _M.has_active_webauthn_modal() and dtype ~= "pin" and dtype ~= "picker" then
        return false
    end
    _M.current = {
        id = id,
        type = dtype,
        message = tostring(message or ""),
        default = tostring(default_val or ""),
        input = (dtype == "pin") and "" or tostring(default_val or ""),
        mask = "",
        choices = choices or {},
        selected_index = 1,
    }

    local modes = package.loaded["modes"] or require("modes")
    if modes and modes.set_mode then
        modes.set_mode(w, "dialog")
    end

    if w and w.emit_signal then
        w:emit_signal("dialog::show", _M.current)
    end
end

--- Update the bullet mask length for an active PIN dialog (plaintext PIN stays in Rust)
function _M.set_pin_mask(w, id, len)
    if _M.current and _M.current.type == "pin" and (not id or _M.current.id == id) then
        local n = math.max(0, math.floor(tonumber(len) or 0))
        _M.current.mask = string.rep("●", n)
        _M.current.input = ""
    end
end

--- Dismiss a dialog request if matching
function _M.dismiss(w, id)
    w = w or _G.w
    if _M.current and (not id or _M.current.id == id) then
        local old_id = _M.current.id
        _M.current.input = ""
        _M.current.mask = ""
        _M.current = nil
        local modes = package.loaded["modes"] or require("modes")
        if modes and modes.get_mode and modes.get_mode() == "dialog" then
            modes.set_mode(w, "normal")
        end
        if w and w.emit_signal then
            w:emit_signal("dialog::dismiss", old_id)
        end
    end
end

--- Confirm the active dialog
function _M.confirm(w)
    w = w or _G.w
    if not _M.current then
        return
    end

    local cur = _M.current
    local val = nil
    if cur.type == "prompt" then
        val = cur.input
    elseif cur.type == "picker" then
        val = tostring(cur.selected_index or 1)
    end
    cur.input = ""
    cur.mask = ""

    if w and w.confirm_dialog then
        w:confirm_dialog(cur.id, val)
    elseif w and w.respond_dialog then
        w:respond_dialog(cur.id, true, val)
    end
    val = nil

    _M.current = nil
    local modes = package.loaded["modes"]
    if modes and modes.get_mode and modes.get_mode() == "dialog" then
        modes.set_mode(w, "normal")
    end
end

--- Select and confirm a specific 1-based choice in a picker dialog
function _M.select_index(w, idx)
    w = w or _G.w
    if not _M.current or _M.current.type ~= "picker" then
        return
    end
    local count = #(_M.current.choices or {})
    if idx >= 1 and idx <= count then
        _M.current.selected_index = idx
        _M.confirm(w)
    end
end

--- Cancel the active dialog
function _M.cancel(w)
    w = w or _G.w
    if not _M.current then
        return
    end

    local cur = _M.current
    cur.input = ""
    cur.mask = ""
    if w and w.cancel_dialog then
        w:cancel_dialog(cur.id)
    elseif w and w.respond_dialog then
        w:respond_dialog(cur.id, false, nil)
    end

    _M.current = nil
    local modes = package.loaded["modes"]
    if modes and modes.get_mode and modes.get_mode() == "dialog" then
        modes.set_mode(w, "normal")
    end
end

--- Get declarative UI node for the active dialog
function _M.get_view(w)
    w = w or _G.w
    if not _M.current then
        return nil
    end
    return ui_dialog.build(_M.current, w)
end

return _M
