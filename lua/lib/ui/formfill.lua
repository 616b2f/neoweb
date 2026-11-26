-- lua/lib/ui/formfill.lua
-- Declarative formfill completion popup overlay using ui/item_list.lua
-- SECURITY: Receives only safe metadata (never plaintext passwords).

local ui = require("ui")
local item_list = require("ui.item_list")

local _M = {}

--- Build declarative formfill overlay element
-- @param data table: { origin = string, items = array of { id, kind, title, description, badge }, selected_index = number }
-- @param w window userdata
function _M.build(data, w)
    w = w or _G.w
    if not data or not data.items or #data.items == 0 then
        return nil
    end

    local cancel_cb = ui.register_callback(function ()
        local ff = package.loaded["formfill"]
        if ff and ff.cancel then
            ff.cancel(w)
        end
    end)

    local header = ui.row({
        ui.text("[FORMFILL] ", { size = 12, color = "cyan" }),
        ui.text(tostring(data.origin or ""), { size = 12, color = "primary", width = "fill" }),
        ui.space({ width = 12 }),
        ui.button(
            ui.text(" Cancel (<Esc>) ", { size = 11, color = "primary" }),
            { callback_id = cancel_cb, style = "item_normal" }
        ),
    }, { spacing = 4, align = "center", width = "fill" })

    local sel = data.selected_index or 1
    local list_items = {}
    for i, it in ipairs(data.items) do
        table.insert(list_items, {
            id = it.id,
            kind = it.kind,
            title = it.title or "",
            description = it.description or "",
            badge = it.badge or "",
            selected = (i == sel),
        })
    end

    local list_view = item_list.build({
        items = list_items,
        selected_index = sel,
        max_visible = 8,
        title_width = 180,
        on_select = function (_item, idx)
            local ff = package.loaded["formfill"]
            if ff and ff.select_index then
                ff.select_index(w, idx)
            end
        end,
    })

    return ui.container(
        ui.column({ header, list_view }, { spacing = 4, width = "fill" }),
        { padding = { 6, 10 }, width = "fill", style = "dark" }
    )
end

return _M
