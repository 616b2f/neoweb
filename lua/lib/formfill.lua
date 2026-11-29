-- lua/lib/formfill.lua
-- Formfiller extension state & command/keybind handlers.
-- SECURITY: Plaintext passwords are NEVER stored in or passed to Lua.

local ui_formfill = require("ui.formfill")

local _M = {}

_M.current = nil
_M.profiles = {}

--- Register a non-secret user profile in Lua configuration
function _M.add_profile(profile)
    if type(profile) ~= "table" or not profile.name or profile.name == "" then
        return
    end
    table.insert(_M.profiles, {
        name = tostring(profile.name),
        username = profile.username and tostring(profile.username) or nil,
        email = profile.email and tostring(profile.email) or nil,
        tel = profile.tel and tostring(profile.tel) or nil,
        address = profile.address and tostring(profile.address) or nil,
    })
end

function _M.get_profiles()
    return _M.profiles
end

--- Trigger formfill inspection & popup (or direct profile fill) on the active tab
function _M.trigger(w, profile_name)
    w = w or _G.w
    if profile_name and profile_name:match("^%s*$") then
        profile_name = nil
    end
    if w and w.formfill_trigger then
        w:formfill_trigger(profile_name)
    end
end

--- Trigger saving visible login credentials from the active tab to Secret Service
function _M.save(w)
    w = w or _G.w
    if w and w.formfill_save then
        w:formfill_save()
    end
end

--- Show the formfill candidate picker overlay (metadata only, never passwords)
function _M.show(w, origin, items)
    w = w or _G.w
    if not items or #items == 0 then
        return
    end
    local modes = package.loaded["modes"] or require("modes")
    local cur_mode = (modes and modes.get_mode) and modes.get_mode() or "normal"
    local return_mode = (cur_mode == "formfill") and "normal" or cur_mode

    _M.current = {
        origin = tostring(origin or ""),
        items = items,
        selected_index = 1,
        return_mode = return_mode,
    }

    if modes and modes.set_mode then
        modes.set_mode(w, "formfill")
    end
end

--- Confirm the currently selected formfill candidate
function _M.confirm(w)
    w = w or _G.w
    local cur = _M.current
    if not cur then
        return
    end
    local idx = cur.selected_index or 1
    local item = cur.items and cur.items[idx]
    local return_mode = cur.return_mode or "normal"
    local origin = cur.origin
    _M.current = nil

    local modes = package.loaded["modes"]
    if modes and modes.get_mode and modes.get_mode() == "formfill" then
        modes.set_mode(w, return_mode)
    end

    if not item or not w then
        return
    end
    if item.kind == "credential" and w.formfill_select_credential then
        w:formfill_select_credential(origin, item.id)
    elseif item.kind == "profile" and w.formfill_select_profile then
        w:formfill_select_profile(origin, item.id)
    end
end

--- Select and confirm a 1-based candidate index
function _M.select_index(w, idx)
    w = w or _G.w
    if not _M.current then
        return
    end
    local count = #(_M.current.items or {})
    if idx >= 1 and idx <= count then
        _M.current.selected_index = idx
        _M.confirm(w)
    end
end

--- Cancel the formfill popup and restore previous mode
function _M.cancel(w)
    w = w or _G.w
    local cur = _M.current
    if not cur then
        return
    end
    local return_mode = cur.return_mode or "normal"
    _M.current = nil

    local modes = package.loaded["modes"]
    if modes and modes.get_mode and modes.get_mode() == "formfill" then
        modes.set_mode(w, return_mode)
    end
end

--- Dismiss any active formfill overlay (used on navigation or tab switch)
function _M.dismiss(w)
    _M.cancel(w)
end

--- Get declarative UI node for the active formfill overlay
function _M.get_view(w)
    w = w or _G.w
    if not _M.current then
        return nil
    end
    return ui_formfill.build(_M.current, w)
end

return _M
